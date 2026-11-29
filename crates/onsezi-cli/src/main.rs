//! ÖNSEZİ komut satırı aracı.
//!
//! ```text
//! onsezi demo     [--seed N] [--surge X] [--reps N] [--bench N] [--out DIR]
//! onsezi forecast --input plant.json [--theta X] [--bucket H] [--horizon N] [--out DIR]
//! ```

mod report;
mod validation;

use onsezi_core::PlantSnapshot;
use onsezi_darbogaz::{forecast, Config, Forecast};
use onsezi_sim::{generate, simulate, Scenario, ScenarioParams};
use serde::Serialize;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Instant;

const MAX_INPUT_BYTES: u64 = 256 * 1024 * 1024;

const HELP: &str = "ÖNSEZİ — ERP darboğaz erken uyarı

KULLANIM:
  onsezi demo     [--seed N] [--surge X] [--reps N] [--bench N] [--out DIR]
      Sentetik tesis üretir, tahmin yapar, kesikli olay simülasyonuyla doğrular,
      N tohum üzerinde CRP'ye karşı kıyaslar ve HTML rapor yazar.
  onsezi forecast --input plant.json [--theta X] [--bucket H] [--horizon N] [--out DIR]
      Kendi verinle (PlantSnapshot JSON) tahmin ve HTML rapor üretir.

Varsayılanlar: --seed 1 --surge 2.0 --reps 300 --bench 20 --theta 3 --bucket 8 --horizon 42 --out onsezi-cikti";

struct Args {
    cmd: String,
    opts: HashMap<String, String>,
}

fn parse_args() -> Result<Args, String> {
    let mut it = std::env::args().skip(1);
    let cmd = it.next().unwrap_or_else(|| "--help".into());
    let mut opts = HashMap::new();
    while let Some(k) = it.next() {
        let key = k.strip_prefix("--").ok_or_else(|| format!("beklenmeyen argüman: {k}"))?;
        let v = it.next().ok_or_else(|| format!("--{key} için değer eksik"))?;
        opts.insert(key.to_string(), v);
    }
    Ok(Args { cmd, opts })
}

fn get<T: std::str::FromStr>(a: &Args, key: &str, default: T) -> Result<T, String> {
    match a.opts.get(key) {
        Some(v) => v.parse().map_err(|_| format!("--{key} geçersiz: {v}")),
        None => Ok(default),
    }
}

fn write_json<T: Serialize>(dir: &Path, name: &str, v: &T) -> Result<PathBuf, String> {
    let p = dir.join(name);
    let s = serde_json::to_string_pretty(v).map_err(|e| e.to_string())?;
    std::fs::write(&p, s).map_err(|e| format!("{}: {e}", p.display()))?;
    Ok(p)
}

fn config_from(a: &Args) -> Result<Config, String> {
    let d = Config::default();
    Ok(Config {
        theta: get(a, "theta", d.theta)?,
        bucket_hours: get(a, "bucket", d.bucket_hours)?,
        horizon_buckets: get(a, "horizon", d.horizon_buckets)?,
        ..d
    })
}

/// Bir tohum için kıyas satırı.
#[derive(Serialize, Clone)]
pub struct BenchRow {
    pub seed: u64,
    pub onsezi_precision: f64,
    pub onsezi_recall: f64,
    pub onsezi_f1: f64,
    pub crp_precision: f64,
    pub crp_recall: f64,
    pub crp_f1: f64,
    pub true_alarm_cells: usize,
    pub caught_crp_missed: usize,
    pub late_agreement: f64,
    pub mae_wait_hours: f64,
}

#[derive(Serialize, Clone)]
pub struct Bench {
    pub seeds: usize,
    pub surge: f64,
    pub replications: usize,
    pub rows: Vec<BenchRow>,
    pub mean: BenchRow,
}

fn run_one(sc: &Scenario, cfg: &Config, reps: usize, sim_seed: u64) -> Result<(Forecast, validation::Validation, onsezi_sim::SimTruth), String> {
    let t0 = Instant::now();
    let f = forecast(&sc.snapshot, cfg).map_err(|e| e.to_string())?;
    let fms = t0.elapsed().as_secs_f64() * 1000.0;
    let t1 = Instant::now();
    let sim = simulate(&sc.snapshot, &sc.truth, cfg.bucket_hours, cfg.horizon_buckets, reps, sim_seed);
    let sms = t1.elapsed().as_secs_f64() * 1000.0;
    let v = validation::validate(&f, &sim, fms, sms);
    Ok((f, v, sim))
}

fn bench_row(seed: u64, v: &validation::Validation) -> BenchRow {
    BenchRow {
        seed,
        onsezi_precision: v.onsezi.precision,
        onsezi_recall: v.onsezi.recall,
        onsezi_f1: v.onsezi.f1,
        crp_precision: v.crp.precision,
        crp_recall: v.crp.recall,
        crp_f1: v.crp.f1,
        true_alarm_cells: v.true_alarm_cells,
        caught_crp_missed: v.caught_crp_missed,
        late_agreement: v.late_agree as f64 / v.orders.max(1) as f64,
        mae_wait_hours: v.mae_wait_hours,
    }
}

fn demo(a: &Args) -> Result<(), String> {
    let seed: u64 = get(a, "seed", 1)?;
    let surge: f64 = get(a, "surge", 2.0)?;
    let reps: usize = get(a, "reps", 300)?;
    let nbench: usize = get(a, "bench", 20)?;
    if reps == 0 || reps > 100_000 || nbench > 1000 {
        return Err("--reps 1..100000, --bench 0..1000 olmalı".into());
    }
    let out = PathBuf::from(a.opts.get("out").cloned().unwrap_or_else(|| "onsezi-cikti".into()));
    std::fs::create_dir_all(&out).map_err(|e| e.to_string())?;
    let cfg = config_from(a)?;
    let params = ScenarioParams { seed, surge: (96.0, 168.0, surge), ..Default::default() };

    let sc = generate(&params);
    eprintln!("» Senaryo: {} sipariş, {} iş merkezi", sc.snapshot.orders.len(), sc.snapshot.work_centers.len());
    let (f, v, sim) = run_one(&sc, &cfg, reps, seed.wrapping_mul(13))?;
    eprintln!(
        "» Tahmin {:.1} ms ({} iterasyon), simülasyon {} tekrar {:.0} ms",
        v.forecast_ms, f.iterations, reps, v.simulation_ms
    );

    let mut rows = Vec::new();
    for s in 1..=nbench as u64 {
        let sc_b = generate(&ScenarioParams { seed: s, surge: (96.0, 168.0, surge), ..Default::default() });
        let (_, vb, _) = run_one(&sc_b, &cfg, reps, s.wrapping_mul(13))?;
        rows.push(bench_row(s, &vb));
    }
    let bench = if rows.is_empty() {
        None
    } else {
        let n = rows.len() as f64;
        let m = |g: fn(&BenchRow) -> f64| rows.iter().map(g).sum::<f64>() / n;
        let mean = BenchRow {
            seed: 0,
            onsezi_precision: m(|r| r.onsezi_precision),
            onsezi_recall: m(|r| r.onsezi_recall),
            onsezi_f1: m(|r| r.onsezi_f1),
            crp_precision: m(|r| r.crp_precision),
            crp_recall: m(|r| r.crp_recall),
            crp_f1: m(|r| r.crp_f1),
            true_alarm_cells: rows.iter().map(|r| r.true_alarm_cells).sum(),
            caught_crp_missed: rows.iter().map(|r| r.caught_crp_missed).sum(),
            late_agreement: m(|r| r.late_agreement),
            mae_wait_hours: m(|r| r.mae_wait_hours),
        };
        eprintln!(
            "» {} tohum kıyas: ÖNSEZİ F1 {:.2} | CRP F1 {:.2}",
            rows.len(), mean.onsezi_f1, mean.crp_f1
        );
        Some(Bench { seeds: rows.len(), surge, replications: reps, rows: rows.clone(), mean })
    };

    write_json(&out, "senaryo.json", &sc.snapshot)?;
    write_json(&out, "tahmin.json", &f)?;
    write_json(&out, "dogrulama.json", &(&v, &bench))?;
    let html = report::render(&report::ReportInput {
        title: "ÖNSEZİ · Darboğaz tahmini (demo)",
        description: &sc.description,
        snapshot: &sc.snapshot,
        forecast: &f,
        validation: Some(&v),
        sim: Some(&sim),
        truth: Some(&sc.truth),
        bench: bench.as_ref(),
    });
    let p = out.join("rapor.html");
    std::fs::write(&p, html).map_err(|e| e.to_string())?;
    print_summary(&f);
    eprintln!("» Rapor: {}", p.display());
    Ok(())
}

fn run_forecast(a: &Args) -> Result<(), String> {
    let input = a.opts.get("input").ok_or("--input gerekli")?;
    let meta = std::fs::metadata(input).map_err(|e| format!("{input}: {e}"))?;
    if meta.len() > MAX_INPUT_BYTES {
        return Err(format!("girdi dosyası çok büyük (> {} MB)", MAX_INPUT_BYTES / 1024 / 1024));
    }
    let text = std::fs::read_to_string(input).map_err(|e| format!("{input}: {e}"))?;
    let snap: PlantSnapshot = serde_json::from_str(&text).map_err(|e| format!("JSON okunamadı: {e}"))?;
    let cfg = config_from(a)?;
    let f = forecast(&snap, &cfg).map_err(|e| e.to_string())?;
    let out = PathBuf::from(a.opts.get("out").cloned().unwrap_or_else(|| "onsezi-cikti".into()));
    std::fs::create_dir_all(&out).map_err(|e| e.to_string())?;
    write_json(&out, "tahmin.json", &f)?;
    let html = report::render(&report::ReportInput {
        title: "ÖNSEZİ · Darboğaz tahmini",
        description: input,
        snapshot: &snap,
        forecast: &f,
        validation: None,
        sim: None,
        truth: None,
        bench: None,
    });
    let p = out.join("rapor.html");
    std::fs::write(&p, html).map_err(|e| e.to_string())?;
    print_summary(&f);
    eprintln!("» Rapor: {}", p.display());
    Ok(())
}

fn print_summary(f: &Forecast) {
    if f.alerts.is_empty() {
        println!("Uyarı yok: ufuk boyunca hiçbir iş merkezinde bekleme {}τ'yu geçmiyor.", f.config.theta);
        return;
    }
    println!("UYARILAR (bekleme > {}×işlem süresi):", f.config.theta);
    for al in &f.alerts {
        println!(
            "  {:<7} {:<10} {:>5.0} saat sonra  tepe {:>5.1}τ  maks ρ {:.2}  {}",
            al.work_center.0,
            al.work_center_name,
            al.starts_in_hours,
            al.peak_ratio,
            al.max_rho,
            match (al.kind, al.crp_first_bucket) {
                (_, None) => "CRP görmüyor",
                (onsezi_darbogaz::AlertKind::Queue, Some(_)) => "kuyruk",
                (onsezi_darbogaz::AlertKind::Backlog, Some(_)) => "kapasite aşımı",
            }
        );
    }
}

fn main() -> ExitCode {
    let a = match parse_args() {
        Ok(a) => a,
        Err(e) => {
            eprintln!("hata: {e}\n\n{HELP}");
            return ExitCode::from(2);
        }
    };
    let r = match a.cmd.as_str() {
        "demo" => demo(&a),
        "forecast" => run_forecast(&a),
        "-h" | "--help" | "help" => {
            println!("{HELP}");
            Ok(())
        }
        other => Err(format!("bilinmeyen komut: {other}\n\n{HELP}")),
    };
    match r {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("hata: {e}");
            ExitCode::FAILURE
        }
    }
}

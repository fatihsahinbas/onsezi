//! Tek dosyalık, bağımlılıksız HTML rapor (satır içi SVG + küçük JS).

use crate::validation::Validation;
use crate::Bench;
use onsezi_core::PlantSnapshot;
use onsezi_darbogaz::{AlertKind, Forecast};
use onsezi_sim::{SimTruth, TrueProfile};
use std::fmt::Write;

pub struct ReportInput<'a> {
    pub title: &'a str,
    pub description: &'a str,
    pub snapshot: &'a PlantSnapshot,
    pub forecast: &'a Forecast,
    pub validation: Option<&'a Validation>,
    pub sim: Option<&'a SimTruth>,
    pub truth: Option<&'a [TrueProfile]>,
    pub bench: Option<&'a Bench>,
}

fn esc(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

/// JSON'u <script> içine güvenle gömmek için
fn js_safe(s: String) -> String {
    s.replace('<', "\\u003c").replace('>', "\\u003e").replace('&', "\\u0026")
}

fn bucket_label(b: usize, bh: f64) -> String {
    let per_day = (24.0 / bh).round() as usize;
    if per_day >= 1 && ((24.0 / bh) - per_day as f64).abs() < 1e-9 {
        format!("Gün {} · Vardiya {}", b / per_day + 1, b % per_day + 1)
    } else {
        format!("+{:.0} sa", b as f64 * bh)
    }
}

fn fmt_hours(h: f64) -> String {
    if h >= 48.0 {
        format!("{:.1} gün", h / 24.0)
    } else {
        format!("{h:.0} saat")
    }
}

const BINS: [f64; 6] = [0.5, 1.0, 2.0, 3.0, 5.0, 10.0];
const BIN_LABELS: [&str; 7] = ["< 0,5", "0,5–1", "1–2", "2–3", "3–5", "5–10", "≥ 10"];

fn bin(v: f64) -> usize {
    BINS.iter().position(|&b| v < b).unwrap_or(BINS.len())
}

struct HeatCell {
    closed: bool,
    value: Option<f64>,
    alarm: bool,
    tip: String,
}

fn heatmap(id: &str, rows: &[(String, String)], cells: &[Vec<HeatCell>], bh: f64) -> String {
    let nb = cells.first().map_or(0, |r| r.len());
    let (lw, cw, ch, gap, top) = (150.0, 20.0, 26.0, 2.0, 22.0);
    let w = lw + nb as f64 * cw;
    let h = top + rows.len() as f64 * ch + 4.0;
    let mut s = String::new();
    let _ = write!(
        s,
        r#"<svg id="{id}" class="heat" viewBox="0 0 {w} {h}" role="img" aria-label="Isı haritası: iş merkezi × vardiya">"#
    );
    let per_day = (24.0 / bh).round().max(1.0) as usize;
    for b in (0..nb).step_by(per_day) {
        let x = lw + b as f64 * cw;
        let _ = write!(
            s,
            r#"<text class="tick" x="{}" y="14">G{}</text><line class="daytick" x1="{x}" x2="{x}" y1="{}" y2="{}"/>"#,
            x + 2.0,
            b / per_day + 1,
            top - 4.0,
            h - 2.0
        );
    }
    for (r, (code, name)) in rows.iter().enumerate() {
        let y = top + r as f64 * ch;
        let _ = write!(
            s,
            r#"<text class="rowlab" x="0" y="{}"><tspan class="code">{}</tspan> {}</text>"#,
            y + ch / 2.0 + 4.0,
            esc(code),
            esc(name)
        );
        for (b, c) in cells[r].iter().enumerate() {
            let x = lw + b as f64 * cw;
            let class = if c.closed {
                "closed".to_string()
            } else {
                match c.value {
                    Some(v) => format!("b{}", bin(v)),
                    None => "empty".into(),
                }
            };
            let _ = write!(
                s,
                r#"<rect class="cell {class}" x="{}" y="{}" width="{}" height="{}" rx="2" data-t="{}"/>"#,
                x + gap / 2.0,
                y + gap / 2.0,
                cw - gap,
                ch - gap,
                esc(&c.tip)
            );
            if c.alarm {
                let _ = write!(
                    s,
                    r#"<rect class="alarm" x="{}" y="{}" width="{}" height="{}" rx="2" pointer-events="none"/>"#,
                    x + 2.0,
                    y + 2.0,
                    cw - 4.0,
                    ch - 4.0
                );
            }
        }
    }
    s.push_str("</svg>");
    s
}

fn legend(theta: f64) -> String {
    let mut s = String::from(r#"<div class="legend" aria-label="Lejant">"#);
    s.push_str(r#"<span class="lg-title">Bekleme / ortalama işlem süresi (Wq/τ)</span>"#);
    for (i, l) in BIN_LABELS.iter().enumerate() {
        let _ = write!(s, r#"<span class="lg"><svg width="14" height="14"><rect class="cell b{i}" width="14" height="14" rx="2"/></svg>{l}</span>"#);
    }
    let _ = write!(
        s,
        r#"<span class="lg"><svg width="14" height="14"><rect class="cell closed" width="14" height="14" rx="2"/></svg>Kapalı vardiya</span>
<span class="lg"><svg width="16" height="16"><rect class="alarm" x="1" y="1" width="14" height="14" rx="2"/></svg><span class="crit">▲</span> Uyarı: Wq &gt; {theta}τ</span>"#
    );
    s.push_str("</div>");
    s
}

pub fn render(inp: &ReportInput) -> String {
    let f = inp.forecast;
    let cfg = &f.config;
    let bh = cfg.bucket_hours;
    let nb = cfg.horizon_buckets;
    let nw = f.work_centers.len();
    let theta = cfg.theta;
    let rows: Vec<(String, String)> = (0..nw)
        .map(|j| (f.work_centers[j].0.clone(), f.work_center_names[j].clone()))
        .collect();

    // --- tahmin ısı haritası
    let pred_cells: Vec<Vec<HeatCell>> = (0..nw)
        .map(|j| {
            (0..nb)
                .map(|t| {
                    let c = &f.grid[j][t];
                    let closed = c.open_hours <= 0.0;
                    let has = c.arrivals > 0;
                    HeatCell {
                        closed,
                        value: if has { Some(c.wq_ratio) } else { None },
                        alarm: !closed && has && c.wq_ratio > theta,
                        tip: format!(
                            "{} · {}|{}|Geliş: {} iş · {:.1} makine-saat|Kapasite: {:.0} makine-saat|ρ (öğrenilmiş süre): {:.2}|CRP yükü (planlı süre): %{:.0}|Tahmini bekleme: {:.1} saat ({:.1}τ)",
                            f.work_centers[j].0,
                            f.work_center_names[j],
                            bucket_label(t, bh),
                            c.arrivals,
                            c.work_hours,
                            c.capacity_hours,
                            c.rho,
                            c.crp_load * 100.0,
                            c.wq_hours,
                            c.wq_ratio
                        ),
                    }
                })
                .collect()
        })
        .collect();

    let sim_cells: Option<Vec<Vec<HeatCell>>> = inp.sim.map(|sim| {
        (0..nw)
            .map(|j| {
                (0..nb)
                    .map(|t| {
                        let closed = f.grid[j][t].open_hours <= 0.0;
                        let has = sim.mean_arrivals[j][t] >= 0.5;
                        let r = sim.mean_wait[j][t] / f.tau_ref[j];
                        HeatCell {
                            closed,
                            value: if has { Some(r) } else { None },
                            alarm: !closed && has && r > theta,
                            tip: format!(
                                "{} · {}|{}|Simülasyon ({} tekrar)|Ortalama geliş: {:.1} iş|Ölçülen bekleme: {:.1} saat ({:.1}τ)|ÖNSEZİ tahmini: {:.1} saat",
                                f.work_centers[j].0,
                                f.work_center_names[j],
                                bucket_label(t, bh),
                                sim.replications,
                                sim.mean_arrivals[j][t],
                                sim.mean_wait[j][t],
                                r,
                                f.grid[j][t].wq_hours
                            ),
                        }
                    })
                    .collect()
            })
            .collect()
    });

    // --- çizgi grafik verisi (JS çizer): günlük toplulaştırma.
    // Kapalı vardiyalar çizgiyi parçalamasın diye gün bazında: bekleme geliş ağırlıklı ortalama,
    // yük = günlük gelen iş / günlük kapasite.
    let per_day = (24.0 / bh).round().max(1.0) as usize;
    let ndays = nb.div_ceil(per_day);
    let round2 = |v: f64| (v * 100.0).round() / 100.0;
    let series_json = {
        let mut wcs = Vec::new();
        for j in 0..nw {
            let mut pred = Vec::new();
            let mut sim_v = Vec::new();
            let mut rho = Vec::new();
            let mut crp = Vec::new();
            for d in 0..ndays {
                let (mut pw, mut pn, mut sw, mut sn) = (0.0, 0.0, 0.0, 0.0);
                let (mut work, mut planned, mut cap) = (0.0, 0.0, 0.0);
                for t in d * per_day..((d + 1) * per_day).min(nb) {
                    let c = &f.grid[j][t];
                    if c.open_hours > 0.0 && c.arrivals > 0 {
                        pw += c.wq_ratio * c.arrivals as f64;
                        pn += c.arrivals as f64;
                    }
                    if let Some(s) = inp.sim {
                        if c.open_hours > 0.0 && s.mean_arrivals[j][t] > 0.0 {
                            sw += s.mean_wait[j][t] / f.tau_ref[j] * s.mean_arrivals[j][t];
                            sn += s.mean_arrivals[j][t];
                        }
                    }
                    work += c.work_hours;
                    planned += c.crp_load * c.capacity_hours;
                    cap += c.capacity_hours;
                }
                pred.push((pn > 0.0).then(|| round2(pw / pn)));
                sim_v.push((sn >= 0.5).then(|| round2(sw / sn)));
                rho.push((cap > 0.0).then(|| round2(work / cap)));
                crp.push((cap > 0.0).then(|| round2(planned / cap)));
            }
            wcs.push(serde_json::json!({
                "id": f.work_centers[j].0, "name": f.work_center_names[j],
                "pred": pred, "sim": inp.sim.map(|_| sim_v), "rho": rho, "crp": crp
            }));
        }
        let labels: Vec<String> = (0..ndays).map(|d| format!("Gün {}", d + 1)).collect();
        let focus = f
            .alerts
            .iter()
            .max_by(|a, b| a.peak_ratio.total_cmp(&b.peak_ratio))
            .and_then(|a| f.work_centers.iter().position(|w| w == &a.work_center))
            .unwrap_or(0);
        js_safe(
            serde_json::json!({
                "labels": labels, "wcs": wcs, "theta": theta, "focus": focus, "perDay": 1
            })
            .to_string(),
        )
    };

    // --- özet kutuları
    let first = f.alerts.iter().min_by(|a, b| a.start_bucket.cmp(&b.start_bucket));
    let crp_blind = f.alerts.iter().filter(|a| a.crp_first_bucket.is_none()).count();
    let late = f.orders.iter().filter(|o| o.late_hours > 0.0).count();
    let mut tiles = String::new();
    let _ = write!(
        tiles,
        r#"<div class="tile"><div class="tl">İlk uyarı</div><div class="tv">{}</div><div class="ts">{}</div></div>"#,
        first.map_or("Yok".into(), |a| esc(&a.work_center_name)),
        first.map_or("Ufuk boyunca eşik aşılmıyor".into(), |a| format!(
            "{} sonra · {}",
            fmt_hours(a.starts_in_hours),
            bucket_label(a.start_bucket, bh)
        ))
    );
    let _ = write!(
        tiles,
        r#"<div class="tile"><div class="tl">Uyarı bölümü</div><div class="tv">{}</div><div class="ts">{} tanesini klasik CRP hiç görmüyor</div></div>"#,
        f.alerts.len(),
        crp_blind
    );
    let _ = write!(
        tiles,
        r#"<div class="tile"><div class="tl">Gecikmesi beklenen sipariş</div><div class="tv">{late}</div><div class="ts">toplam {} siparişten</div></div>"#,
        f.orders.len()
    );
    if let Some(b) = inp.bench {
        let _ = write!(
            tiles,
            r#"<div class="tile"><div class="tl">Doğruluk (F1, {} senaryo)</div><div class="tv">{:.2} <span class="vs">vs CRP {:.2}</span></div><div class="ts">Yer gerçeği: {} tekrarlı simülasyon</div></div>"#,
            b.seeds, b.mean.onsezi_f1, b.mean.crp_f1, b.replications
        );
    }

    // --- uyarı tablosu
    let mut alerts = String::new();
    for a in &f.alerts {
        let contrib: Vec<String> = a
            .contributors
            .iter()
            .map(|c| format!("{} ({:.1} sa)", esc(&c.order.0), c.work_hours))
            .collect();
        let _ = write!(
            alerts,
            "<tr><td><b>{}</b> {}</td><td>{}</td><td class=num>{}</td><td class=num>{:.1}τ · {:.1} sa</td><td class=num>{:.2}</td><td>{}</td><td>{}</td><td>{}</td></tr>",
            esc(&a.work_center.0),
            esc(&a.work_center_name),
            bucket_label(a.start_bucket, bh),
            fmt_hours(a.starts_in_hours),
            a.peak_ratio,
            a.peak_wq_hours,
            a.max_rho,
            match a.kind {
                AlertKind::Queue => "Kuyruk (ρ &lt; 1)",
                AlertKind::Backlog => "Kapasite aşımı (ρ &gt; 1)",
            },
            match a.crp_first_bucket {
                None => "<span class=crit>▲</span> Görmüyor".to_string(),
                Some(b) if b == a.start_bucket => "Aynı vardiyada".to_string(),
                Some(b) => format!("{} vardiya sonra", b - a.start_bucket),
            },
            contrib.join(", ")
        );
    }
    if alerts.is_empty() {
        alerts = "<tr><td colspan=8>Uyarı yok.</td></tr>".into();
    }

    let mut shifts = String::new();
    for s in &f.shifts {
        let name = |id: &onsezi_core::WorkCenterId| {
            let j = f.work_centers.iter().position(|w| w == id).unwrap_or(0);
            format!("{} {}", esc(&id.0), esc(&f.work_center_names[j]))
        };
        let _ = write!(
            shifts,
            "<li><b>{}</b> ({} sonra): {} → <b>{}</b></li>",
            bucket_label(s.bucket, bh),
            fmt_hours(s.at_hours),
            s.from.as_ref().map_or("—".into(), name),
            name(&s.to)
        );
    }

    let mut late_rows = String::new();
    let mut lo: Vec<_> = f.orders.iter().enumerate().filter(|(_, o)| o.late_hours > 0.0).collect();
    lo.sort_by(|a, b| b.1.late_hours.total_cmp(&a.1.late_hours));
    for (i, o) in lo.iter().take(15) {
        let p = inp.sim.map(|s| format!("%{:.0}", s.late_probability[*i] * 100.0)).unwrap_or("—".into());
        let _ = write!(
            late_rows,
            "<tr><td>{}</td><td class=num>{:.1}</td><td class=num>{:.1}</td><td class=num>{:.1}</td><td class=num>{}</td></tr>",
            esc(&o.order.0), o.due, o.predicted_finish, o.late_hours, p
        );
    }

    let mut prof = String::new();
    for j in 0..nw {
        let p = &f.profiles[j];
        let t = inp
            .truth
            .map(|t| format!("<td class=num>{:.2}</td><td class=num>{:.2}</td>", t[j].multiplier, t[j].scv))
            .unwrap_or_default();
        let wc = &inp.snapshot.work_centers[j];
        let open = wc.calendar.pattern.iter().filter(|&&b| b).count();
        let _ = write!(
            prof,
            "<tr><td><b>{}</b> {}</td><td class=num>{}</td><td class=num>{}/{}</td><td class=num>{}</td><td class=num>{:.2}</td><td class=num>{:.2}</td>{t}</tr>",
            esc(&wc.id.0), esc(&wc.name), wc.machines, open, wc.calendar.pattern.len(), p.samples, p.multiplier, p.scv
        );
    }
    let truth_head = if inp.truth.is_some() { "<th>Gerçek çarpan</th><th>Gerçek SCV</th>" } else { "" };

    let mut valid = String::new();
    if let Some(v) = inp.validation {
        let _ = write!(
            valid,
            r#"<h2>Doğrulama: bu senaryo</h2>
<p class="note">Yer gerçeği: aynı sipariş defteri, gizli gerçek süre profilleriyle {} kez kesikli olay simülasyonunda oynatıldı (çok makineli FIFO kuyruk, vardiya takvimi, lognormal süreler). Bir hücre, simülasyondaki ortalama bekleme {}τ'yu geçiyorsa "gerçek darboğaz" sayıldı. Değerlendirilen hücre: {}.</p>
<table class="nt"><thead><tr><th>Yöntem</th><th>Kesinlik</th><th>Duyarlılık</th><th>F1</th><th>Doğru uyarı</th><th>Yanlış alarm</th><th>Kaçırılan</th></tr></thead><tbody>
<tr><td><b>ÖNSEZİ</b></td><td class=num>{:.2}</td><td class=num>{:.2}</td><td class=num><b>{:.2}</b></td><td class=num>{}</td><td class=num>{}</td><td class=num>{}</td></tr>
<tr><td>Klasik CRP (%100 kuralı)</td><td class=num>{:.2}</td><td class=num>{:.2}</td><td class=num>{:.2}</td><td class=num>{}</td><td class=num>{}</td><td class=num>{}</td></tr>
</tbody></table>
<p class="note">Bekleme tahmini ortalama mutlak hata: <b>{:.2} saat</b> (simülasyondaki ortalama bekleme {:.2} saat). Sipariş gecikme tahmini {} siparişin {}'inde simülasyonla aynı yönde. Tahmin {:.1} ms, simülasyon {:.0} ms sürdü; ama simülasyon gerçek süre dağılımını bilmek zorunda, ÖNSEZİ bunu yalnızca ERP geçmişinden öğreniyor.</p>"#,
            v.replications, theta, v.cells_evaluated,
            v.onsezi.precision, v.onsezi.recall, v.onsezi.f1, v.onsezi.tp, v.onsezi.fp, v.onsezi.fn_,
            v.crp.precision, v.crp.recall, v.crp.f1, v.crp.tp, v.crp.fp, v.crp.fn_,
            v.mae_wait_hours, v.mean_sim_wait_hours, v.orders, v.late_agree, v.forecast_ms, v.simulation_ms
        );
    }
    if let Some(b) = inp.bench {
        let mut rows = String::new();
        for r in &b.rows {
            let _ = write!(
                rows,
                "<tr><td class=num>{}</td><td class=num>{:.2}</td><td class=num>{:.2}</td><td class=num>{:.2}</td><td class=num>{:.2}</td><td class=num>{:.2}</td><td class=num>{:.2}</td><td class=num>{}/{}</td><td class=num>%{:.0}</td></tr>",
                r.seed, r.onsezi_precision, r.onsezi_recall, r.onsezi_f1, r.crp_precision, r.crp_recall, r.crp_f1,
                r.caught_crp_missed, r.true_alarm_cells, r.late_agreement * 100.0
            );
        }
        let m = &b.mean;
        let _ = write!(
            valid,
            r#"<h2>Kıyas: {} farklı senaryo</h2>
<p class="note">Tek senaryo şans eseri iyi çıkabilir. Aynı tesis yapısıyla {} farklı tohumdan sipariş defteri üretildi (talep artışı x{:.1}); her biri {} tekrarlı simülasyonla doğrulandı.</p>
<table class="nt"><thead><tr><th></th><th>Kesinlik</th><th>Duyarlılık</th><th>F1</th></tr></thead><tbody>
<tr><td><b>ÖNSEZİ</b></td><td class=num>{:.2}</td><td class=num>{:.2}</td><td class=num><b>{:.2}</b></td></tr>
<tr><td>Klasik CRP</td><td class=num>{:.2}</td><td class=num>{:.2}</td><td class=num>{:.2}</td></tr>
</tbody></table>
<p class="note">Gerçek darboğaz hücrelerinin <b>{}/{}</b> tanesini CRP kaçırdı, ÖNSEZİ yakaladı. Sipariş gecikme yönü uyumu ortalama <b>%{:.0}</b>.</p>
<details><summary>Senaryo bazında sonuçlar</summary><table class="nt"><thead><tr><th>Tohum</th><th>ÖNSEZİ K</th><th>ÖNSEZİ D</th><th>ÖNSEZİ F1</th><th>CRP K</th><th>CRP D</th><th>CRP F1</th><th>CRP kaçırdı, ÖNSEZİ yakaladı</th><th>Gecikme uyumu</th></tr></thead><tbody>{rows}</tbody></table></details>"#,
            b.seeds, b.seeds, b.surge, b.replications,
            m.onsezi_precision, m.onsezi_recall, m.onsezi_f1, m.crp_precision, m.crp_recall, m.crp_f1,
            m.caught_crp_missed, m.true_alarm_cells, m.late_agreement * 100.0
        );
    }

    let sim_block = sim_cells
        .map(|c| {
            format!(
                r#"<h3>Simülasyon (yer gerçeği)</h3><div class="scroll">{}</div>"#,
                heatmap("heat-sim", &rows, &c, bh)
            )
        })
        .unwrap_or_default();
    let pred_title = if inp.sim.is_some() { "<h3>ÖNSEZİ tahmini</h3>" } else { "" };

    format!(
        r#"<!DOCTYPE html>
<html lang="tr"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width, initial-scale=1">
<title>{title}</title>
<style>{CSS}</style></head>
<body><main class="viz-root">
<header><h1>{title}</h1><p class="sub">{desc}</p>
<p class="sub">Kova: {bh} saat · Ufuk: {nb} kova ({horizon}) · Eşik θ = {theta} · {iters} iterasyon{conv}</p></header>
<section class="tiles">{tiles}</section>

<h2>Nerede, ne zaman kuyruk oluşacak?</h2>
<p class="note">Her hücre: o vardiyada iş merkezine gelen işlerin tahmini kuyruk beklemesi, ortalama işlem süresine oranla. Hücrenin üstüne gelince ayrıntı görünür.</p>
{legend}
{pred_title}<div class="scroll">{heat_pred}</div>
{sim_block}

<h2>Uyarılar</h2>
<div class="scroll"><table><thead><tr><th>İş merkezi</th><th>Başlangıç</th><th>Ne zaman</th><th>Tepe bekleme</th><th>Maks. ρ</th><th>Tür</th><th>Klasik CRP</th><th>En çok yük getiren siparişler</th></tr></thead><tbody>{alerts}</tbody></table></div>

<h2>İş merkezi detayı</h2>
<div class="controls"><label for="wcsel">İş merkezi</label> <select id="wcsel"></select></div>
<p class="note">Günlük değerler. Bekleme: o gün gelen işlerin ortalaması. Yük: günlük gelen iş / günlük kapasite.</p>
<h3 id="t1">Bekleme / işlem süresi</h3><div class="legend" id="lg1"></div><div id="c1" class="chart"></div>
<h3 id="t2">Yük / kapasite</h3><p class="note">CRP planlı süreyi kullanır ve %100'ü bekler. ÖNSEZİ geçmişten öğrendiği gerçek süreyi kullanır ve kuyruğun %100'den çok önce patladığını hesaba katar.</p><div class="legend" id="lg2"></div><div id="c2" class="chart"></div>

<h2>Darboğaz kayması</h2>
<ol class="shifts">{shifts}</ol>

<h2>Gecikmesi beklenen siparişler (ilk 15)</h2>
<div class="scroll"><table class="nt"><thead><tr><th>Sipariş</th><th>Termin (sa)</th><th>Tahmini bitiş (sa)</th><th>Gecikme (sa)</th><th>Simülasyonda gecikme olasılığı</th></tr></thead><tbody>{late_rows}</tbody></table></div>

<h2>Geçmişten öğrenilen profiller</h2>
<p class="note">Çarpan = gerçekleşen / planlanan süre. 1,18 → ERP'deki süreler %18 iyimser. SCV = süre değişkenliği. Az veride değerler öncüle (1,0 ve {prior_scv}) doğru çekilir.</p>
<div class="scroll"><table class="nt"><thead><tr><th>İş merkezi</th><th>Makine</th><th>Açık vardiya</th><th>Geçmiş kayıt</th><th>Öğrenilen çarpan</th><th>Öğrenilen SCV</th>{truth_head}</tr></thead><tbody>{prof}</tbody></table></div>

{valid}

<h2>Yöntem</h2>
<ol class="method">
<li>Geçmişten her iş merkezi için süre çarpanı ve değişkenlik (SCV) öğrenilir; az veri öncüle büzülür.</li>
<li>Siparişler rotaları boyunca ilerletilir: bir operasyonun geliş anı, öncekinin tahmini bitişidir (bekleme + işlem, vardiya takvimiyle).</li>
<li>Her (iş merkezi, vardiya) için λ, ca², cs² hesaplanır. Kuyruk, PSFFA ile zamanda ilerletilir: durağan Sakasegawa G/G/c formülünün tersi bir akışkan diferansiyel denkleme gömülür. Kısa yük kuyruğu anında patlatmaz, süren yük patlatır.</li>
<li>Çıkış değişkenliği Whitt QNA ile bir sonraki istasyona aktarılır.</li>
<li>Bekleme değişince geliş zamanları değişir; yakınsayana kadar tekrarlanır (sabit nokta).</li>
</ol>
<p class="note">Kaynaklar: Kingman (1961) · Sakasegawa (1977) · Whitt, QNA (1983) · Wang, Tipper, Banerjee — PSFFA (1996) · Green ve Kolesar — PSA (1991) · Roser ve ark., active period (2001). Kod: ÖNSEZİ / onsezi-darbogaz (Rust).</p>
<div id="tip" role="tooltip" hidden></div>
</main>
<script id="data" type="application/json">{series_json}</script>
<script>{JS}</script>
</body></html>"#,
        title = esc(inp.title),
        desc = esc(inp.description),
        horizon = fmt_hours(nb as f64 * bh),
        iters = f.iterations,
        conv = if f.converged { ", yakınsadı" } else { ", yakınsamadı (sınır)" },
        legend = legend(theta),
        heat_pred = heatmap("heat-pred", &rows, &pred_cells, bh),
        prior_scv = cfg.prior_scv,
    )
}

const CSS: &str = r#"
.viz-root{color-scheme:light;--surface-1:#fff;--page:#f9f9f9;--text-primary:#191919;--text-secondary:#666;--grid:#e7e7e7;--axis:#c2c2c2;--border:rgba(11,11,11,.10);
--s1:#257de0;--s2:#f47230;--crit:#dc3c3d;--closed:#efefef;
--b0:#cce3fd;--b1:#9dc8f7;--b2:#6aabf1;--b3:#338ced;--b4:#2370cd;--b5:#1757ac;--b6:#0e3d7e}
@media (prefers-color-scheme:dark){:root:where(:not([data-theme="light"])) .viz-root{color-scheme:dark;--surface-1:#191919;--page:#0b0b0b;--text-primary:#efefef;--text-secondary:#9c9c9c;--grid:#303030;--axis:#474747;--border:rgba(255,255,255,.10);
--s1:#338ced;--s2:#e76624;--closed:#2a2a2a;--b0:#0f2a4d;--b1:#0e3d7e;--b2:#1757ac;--b3:#2370cd;--b4:#338ced;--b5:#6aabf1;--b6:#b6d5f8}}
:root[data-theme="dark"] .viz-root{color-scheme:dark;--surface-1:#191919;--page:#0b0b0b;--text-primary:#efefef;--text-secondary:#9c9c9c;--grid:#303030;--axis:#474747;--border:rgba(255,255,255,.10);
--s1:#338ced;--s2:#e76624;--closed:#2a2a2a;--b0:#0f2a4d;--b1:#0e3d7e;--b2:#1757ac;--b3:#2370cd;--b4:#338ced;--b5:#6aabf1;--b6:#b6d5f8}
html,body{margin:0}
body{background:var(--page,#f9f9f9)}
.viz-root{font-family:system-ui,-apple-system,"Segoe UI",sans-serif;color:var(--text-primary);background:var(--surface-1);max-width:1040px;margin:0 auto;padding:28px 28px 60px;line-height:1.45}
h1{font-size:26px;margin:0 0 6px}h2{font-size:19px;margin:36px 0 8px}h3{font-size:15px;margin:18px 0 6px;color:var(--text-secondary);font-weight:600}
.sub,.note{color:var(--text-secondary);margin:4px 0;font-size:14px}
.tiles{display:grid;grid-template-columns:repeat(auto-fit,minmax(200px,1fr));gap:12px;margin-top:20px}
.tile{border:1px solid var(--border);border-radius:10px;padding:14px 16px}
.tl{font-size:13px;color:var(--text-secondary)}.tv{font-size:26px;font-weight:650;margin:4px 0}.ts{font-size:13px;color:var(--text-secondary)}
.vs{font-size:15px;font-weight:500;color:var(--text-secondary)}
.scroll{overflow-x:auto}
.heat{width:100%;min-width:760px;display:block}
.tick{font-size:11px;fill:var(--text-secondary)}.daytick{stroke:var(--grid);stroke-width:1}
.rowlab{font-size:12px;fill:var(--text-primary)}.rowlab .code{fill:var(--text-secondary);font-variant-numeric:tabular-nums}
.cell{stroke:none}.cell:hover{stroke:var(--text-primary);stroke-width:1.5}
.b0{fill:var(--b0)}.b1{fill:var(--b1)}.b2{fill:var(--b2)}.b3{fill:var(--b3)}.b4{fill:var(--b4)}.b5{fill:var(--b5)}.b6{fill:var(--b6)}
.closed{fill:var(--closed)}.empty{fill:transparent;stroke:var(--grid);stroke-width:1}
.alarm{fill:none;stroke:var(--crit);stroke-width:2}
.crit{color:var(--crit)}
.legend{display:flex;flex-wrap:wrap;gap:6px 14px;align-items:center;font-size:12px;color:var(--text-secondary);margin:8px 0}
.lg{display:inline-flex;align-items:center;gap:5px}.lg-title{color:var(--text-primary);font-weight:600;margin-right:4px}
.sw{display:inline-block;width:16px;height:2px;vertical-align:middle}
table{border-collapse:collapse;width:100%;font-size:13px;margin:8px 0}
th,td{text-align:left;padding:6px 8px;border-bottom:1px solid var(--grid);vertical-align:top}
th{color:var(--text-secondary);font-weight:600}
table.nt th:not(:first-child){text-align:right}
td.num{text-align:right;font-variant-numeric:tabular-nums;white-space:nowrap}
.controls{display:flex;gap:8px;align-items:center;font-size:14px}
select{font:inherit;padding:4px 8px;border-radius:6px;border:1px solid var(--border);background:var(--surface-1);color:var(--text-primary)}
.chart svg{width:100%;display:block}
.chart .gl{stroke:var(--grid);stroke-width:1}.chart .ax{stroke:var(--axis);stroke-width:1}
.chart .yl,.chart .xl{font-size:11px;fill:var(--text-secondary);font-variant-numeric:tabular-nums}
.chart .ref{stroke:var(--text-secondary);stroke-width:1;stroke-dasharray:4 4}
.chart .reflab{font-size:11px;fill:var(--text-secondary)}
.chart .ln{fill:none;stroke-width:2;stroke-linejoin:round;stroke-linecap:round}
.chart .dl{font-size:12px;fill:var(--text-primary)}
.chart .xh{stroke:var(--text-secondary);stroke-width:1}
.shifts li,.method li{margin:4px 0;font-size:14px}
details summary{cursor:pointer;color:var(--text-secondary);font-size:14px;margin:8px 0}
#tip{position:fixed;z-index:10;pointer-events:none;background:var(--surface-1);color:var(--text-primary);border:1px solid var(--border);border-radius:8px;padding:8px 10px;font-size:12px;box-shadow:0 4px 16px rgba(0,0,0,.12);max-width:320px}
#tip b{display:block;margin-bottom:2px}
"#;

const JS: &str = r#"
(function(){
const D=JSON.parse(document.getElementById('data').textContent);
const tip=document.getElementById('tip');
function showTip(lines,x,y){tip.innerHTML='';lines.forEach((l,i)=>{const e=document.createElement(i===0?'b':'div');e.textContent=l;tip.appendChild(e);});tip.hidden=false;
 const r=tip.getBoundingClientRect();let px=x+14,py=y+14;if(px+r.width>innerWidth-8)px=x-r.width-14;if(py+r.height>innerHeight-8)py=y-r.height-14;tip.style.left=px+'px';tip.style.top=py+'px';}
function hideTip(){tip.hidden=true;}
document.querySelectorAll('.heat .cell').forEach(c=>{c.addEventListener('mousemove',e=>showTip(c.dataset.t.split('|'),e.clientX,e.clientY));c.addEventListener('mouseleave',hideTip);});
const NS='http://www.w3.org/2000/svg';
function el(n,a,p){const e=document.createElementNS(NS,n);for(const k in a)e.setAttribute(k,a[k]);if(p)p.appendChild(e);return e;}
function niceMax(v){if(v<=0)return 1;const p=Math.pow(10,Math.floor(Math.log10(v)));const m=v/p;return (m<=1?1:m<=2?2:m<=5?5:10)*p;}
function line(host,legendHost,series,ref,refLabel,fmt){
 host.innerHTML='';legendHost.innerHTML='';
 const W=980,H=260,L=48,R=150,T=14,B=28,n=D.labels.length;
 let mx=ref;series.forEach(s=>s.v&&s.v.forEach(v=>{if(v!=null&&v>mx)mx=v;}));mx=niceMax(mx*1.05);
 const x=i=>L+(i+0.5)*(W-L-R)/n,y=v=>T+(H-T-B)*(1-v/mx);
 const svg=el('svg',{viewBox:`0 0 ${W} ${H}`,role:'img'},host);
 for(let k=0;k<=4;k++){const v=mx*k/4;el('line',{class:'gl',x1:L,x2:W-R,y1:y(v),y2:y(v)},svg);const t=el('text',{class:'yl',x:L-6,y:y(v)+4,'text-anchor':'end'},svg);t.textContent=fmt(v);}
 el('line',{class:'ax',x1:L,x2:W-R,y1:y(0),y2:y(0)},svg);
 for(let i=0;i<n;i++){const t=el('text',{class:'xl',x:x(i),y:H-8,'text-anchor':'middle'},svg);t.textContent='G'+(i+1);}
 el('line',{class:'ref',x1:L,x2:W-R,y1:y(ref),y2:y(ref)},svg);const rl=el('text',{class:'reflab',x:W-R+6,y:y(ref)+4},svg);rl.textContent=refLabel;
 const shown=series.filter(s=>s.v);const labels=[];
 shown.forEach(s=>{let d='',pen=false;s.v.forEach((v,i)=>{if(v==null){pen=false;return;}d+=(pen?'L':'M')+x(i).toFixed(1)+','+y(v).toFixed(1);pen=true;});
  el('path',{class:'ln',d:d,stroke:s.c},svg);
  s.v.forEach((v,i)=>{if(v!=null)el('circle',{cx:x(i),cy:y(v),r:3,fill:s.c,stroke:'var(--surface-1)','stroke-width':1.5},svg);});
  let li=-1;s.v.forEach((v,i)=>{if(v!=null)li=i;});
  if(li>=0&&shown.length<=4)labels.push({n:s.n,y:y(s.v[li])+4});
  const lg=document.createElement('span');lg.className='lg';lg.innerHTML=`<span class="sw" style="background:${s.c}"></span>`;lg.appendChild(document.createTextNode(s.n));legendHost.appendChild(lg);});
 labels.sort((a,b)=>a.y-b.y);for(let k=1;k<labels.length;k++)if(labels[k].y-labels[k-1].y<14)labels[k].y=labels[k-1].y+14;
 if(labels.length){const ov=labels[labels.length-1].y-(H-B+4);if(ov>0)labels.forEach(l=>l.y-=ov);}
 labels.forEach(l=>{const t=el('text',{class:'dl',x:W-R+6,y:l.y},svg);t.textContent=l.n;});
 const xh=el('line',{class:'xh',y1:T,y2:H-B,visibility:'hidden'},svg);
 const hit=el('rect',{x:L,y:T,width:W-L-R,height:H-T-B,fill:'transparent'},svg);
 hit.addEventListener('mousemove',e=>{const pt=svg.createSVGPoint();pt.x=e.clientX;pt.y=e.clientY;const p=pt.matrixTransform(svg.getScreenCTM().inverse());
  const i=Math.max(0,Math.min(n-1,Math.floor((p.x-L)/((W-L-R)/n))));xh.setAttribute('x1',x(i));xh.setAttribute('x2',x(i));xh.setAttribute('visibility','visible');
  const lines=[D.labels[i]];shown.forEach(s=>lines.push(s.n+': '+(s.v[i]==null?'—':fmt(s.v[i]))));showTip(lines,e.clientX,e.clientY);});
 hit.addEventListener('mouseleave',()=>{xh.setAttribute('visibility','hidden');hideTip();});
}
const css=getComputedStyle(document.querySelector('.viz-root'));
const c1=()=>css.getPropertyValue('--s1').trim(),c2=()=>css.getPropertyValue('--s2').trim();
const sel=document.getElementById('wcsel');
D.wcs.forEach((w,i)=>{const o=document.createElement('option');o.value=i;o.textContent=w.id+' '+w.name;sel.appendChild(o);});
sel.value=D.focus;
function draw(){const w=D.wcs[+sel.value];
 document.getElementById('t1').textContent=w.id+' '+w.name+': bekleme / işlem süresi (Wq/τ)';
 document.getElementById('t2').textContent=w.id+' '+w.name+': gelen iş / kapasite';
 line(document.getElementById('c1'),document.getElementById('lg1'),[{n:'ÖNSEZİ tahmini',v:w.pred,c:c1()},{n:'Simülasyon',v:w.sim,c:c2()}],D.theta,'θ = '+D.theta,v=>v.toFixed(1)+'τ');
 line(document.getElementById('c2'),document.getElementById('lg2'),[{n:'ÖNSEZİ (öğrenilmiş süre)',v:w.rho,c:c1()},{n:'CRP (planlı süre)',v:w.crp,c:c2()}],1,'kapasite',v=>'%'+Math.round(v*100));
}
sel.addEventListener('change',draw);draw();
matchMedia('(prefers-color-scheme: dark)').addEventListener('change',()=>setTimeout(draw,0));
})();
"#;

//! # onsezi-darbogaz
//!
//! ERP sipariş defterinden **ileriye dönük** darboğaz tahmini.
//!
//! Klasik ERP kapasite planlaması (CRP) bir kovadaki yükü kapasiteye böler ve
//! %100'ü geçince uyarır. Kuyruk teorisi ise beklemenin kullanım oranıyla
//! hiperbolik büyüdüğünü söyler: %85 dolu bir tezgahta bile kuyruk patlayabilir.
//!
//! Algoritma (sabit nokta iterasyonu):
//! 1. Geçmişten her iş merkezi için süre çarpanı ve değişkenlik (SCV) öğrenilir
//!    (az veri varsa öncül değere doğru büzülür).
//! 2. Her sipariş rotası boyunca ilerletilir: operasyonun bir iş merkezine geliş
//!    anı = önceki operasyonun tahmini bitişi (bekleme + işlem, vardiya takvimiyle).
//! 3. Her (iş merkezi, vardiya kovası) için λ, ca², cs² hesaplanır. Kuyruk,
//!    PSFFA ile zamanda ilerletilir: durağan Sakasegawa G/G/c formülünün tersi bir
//!    akışkan diferansiyel denklemine gömülür. Böylece kısa süreli yük kuyruğu
//!    anında patlatmaz, uzun süreli yük patlatır; ρ ≥ 1 olunca birikim lineer büyür.
//!    Kuyruk durumu bir sonraki kovaya taşınır.
//! 4. Çıkış değişkenliği Whitt QNA ile bir sonraki istasyona aktarılır.
//! 5. Beklemeler değişince geliş zamanları değişir → 2'ye dön, yakınsayana kadar.
//! 6. Uyarı: `Wq > θ · τ` veya birikim. Darboğaz kayması, ilgili siparişler ve
//!    gecikecek siparişler raporlanır.

pub mod queue;

use onsezi_core::{Hours, OrderId, PlantSnapshot, ValidationError, WorkCenterId};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// Zaman kovası (saat). Varsayılan: 8 (vardiya).
    pub bucket_hours: Hours,
    /// Kaç kova ileri bakılacak.
    pub horizon_buckets: usize,
    /// Uyarı eşiği: bekleme, ortalama işlem süresinin kaç katını geçerse.
    pub theta: f64,
    /// Serbest bırakma akışının SCV'si (Poisson ≈ 1).
    pub release_scv: f64,
    /// Geçmiş yoksa kullanılacak işlem süresi SCV'si.
    pub prior_scv: f64,
    /// Öncülün ağırlığı (sahte gözlem sayısı).
    pub prior_strength: f64,
    /// Geçmiş ayıklama eşiği: log(gerçekleşen / planlanan), medyandan `trim_k · 1.4826 · MAD`
    /// uzaksa kayıt atılır. ERP'de birim hatası, kısmi raporlama veya unutulmuş kapanış
    /// oranı 0.02 ya da 100 yapabilir; aritmetik ortalama ve SCV bunlarla patlar. `0` = kapalı.
    /// Varsayılan 6: lognormal sürede varyansı kuyruktaki birkaç kayıt taşır; 3σ temiz veride
    /// bu gerçek kayıtları atıp SCV'yi düşürüyordu (demo F1 0,805 → 0,797). 6σ'da temiz
    /// kaydın atılma olasılığı ~2e-9, birim hatası ve ×100 yazım hatası yine atılır.
    pub trim_k: f64,
    /// Gerçekleşeni planın birebir kopyası olan kayıtları at (oran = 1). Otomatik raporlama
    /// (geri bildirim / backflush) bu kayıtları üretir; bilgi taşımazlar ve değişkenliği
    /// yapay olarak sıfıra çekerler.
    pub drop_plan_copies: bool,
    pub max_iterations: usize,
    pub tolerance_hours: Hours,
    pub damping: f64,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            bucket_hours: 8.0,
            horizon_buckets: 42,
            theta: 3.0,
            release_scv: 1.0,
            prior_scv: 0.5,
            prior_strength: 10.0,
            trim_k: 6.0,
            drop_plan_copies: true,
            max_iterations: 40,
            tolerance_hours: 0.01,
            damping: 0.5,
        }
    }
}

/// Geçmişten öğrenilen iş merkezi profili.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ServiceProfile {
    /// gerçekleşen / planlanan ortalaması (1.15 → ERP süreleri %15 iyimser)
    pub multiplier: f64,
    /// işlem süresi oranının SCV'si
    pub scv: f64,
    /// hesaba giren kayıt sayısı (ayıklamadan sonra)
    pub samples: usize,
    /// ayıklanan kayıt sayısı (planın kopyası + aykırı)
    #[serde(default)]
    pub excluded: usize,
}

/// Tek (iş merkezi, kova) hücresi.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Cell {
    pub open_hours: Hours,
    pub arrivals: usize,
    /// gelen iş (makine-saat, öğrenilmiş çarpanla)
    pub work_hours: Hours,
    pub capacity_hours: Hours,
    /// kova başında kuyrukta bekleyen iş (makine-saat)
    pub backlog_in: Hours,
    /// kova sonunda kuyrukta bekleyen iş (makine-saat)
    pub backlog_out: Hours,
    /// gelen iş / kapasite (bu kovanın teklif edilen kullanımı)
    pub rho: f64,
    pub ca2: f64,
    pub cs2: f64,
    /// bu kovada gelen işin ortalama kuyruk beklemesi (açık saat)
    pub wq_hours: Hours,
    /// wq / iş merkezinin ortalama işlem süresi
    pub wq_ratio: f64,
    pub cd2: f64,
    /// Klasik CRP yükü: planlı süre / kapasite (bekleme yok, çarpan yok)
    pub crp_load: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum AlertKind {
    /// Kuyruk patlıyor ama gelen iş kapasiteyi aşmıyor (CRP bunu görmez)
    Queue,
    /// Gelen iş kapasiteyi aşıyor (ρ > 1)
    Backlog,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Contributor {
    pub order: OrderId,
    pub work_hours: Hours,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Alert {
    pub work_center: WorkCenterId,
    pub work_center_name: String,
    pub start_bucket: usize,
    pub end_bucket: usize,
    pub starts_in_hours: Hours,
    pub peak_bucket: usize,
    pub peak_wq_hours: Hours,
    pub peak_ratio: f64,
    /// bölüm boyunca en yüksek ρ (gelen iş / kapasite)
    pub max_rho: f64,
    pub kind: AlertKind,
    /// CRP (%100 kuralı) bu bölümde hiç uyarı verir miydi, verirse ilk kova
    pub crp_first_bucket: Option<usize>,
    pub contributors: Vec<Contributor>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BottleneckShift {
    pub bucket: usize,
    pub at_hours: Hours,
    pub from: Option<WorkCenterId>,
    pub to: WorkCenterId,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OrderOutlook {
    pub order: OrderId,
    pub due: Hours,
    pub predicted_finish: Hours,
    pub late_hours: Hours,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Forecast {
    pub config: Config,
    pub work_centers: Vec<WorkCenterId>,
    pub work_center_names: Vec<String>,
    pub profiles: Vec<ServiceProfile>,
    /// iş merkezi başına ortalama işlem süresi (uyarı oranının paydası)
    pub tau_ref: Vec<Hours>,
    /// `grid[iş merkezi][kova]`
    pub grid: Vec<Vec<Cell>>,
    pub alerts: Vec<Alert>,
    pub shifts: Vec<BottleneckShift>,
    pub orders: Vec<OrderOutlook>,
    pub iterations: usize,
    pub converged: bool,
}

#[derive(Debug)]
pub enum ForecastError {
    Invalid(ValidationError),
    BadConfig(&'static str),
}
impl std::fmt::Display for ForecastError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ForecastError::Invalid(e) => write!(f, "girdi geçersiz: {e}"),
            ForecastError::BadConfig(w) => write!(f, "ayar geçersiz: {w}"),
        }
    }
}
impl std::error::Error for ForecastError {}

/// Oranı 1'e bu kadar yakın kayıt "planın kopyası" sayılır.
const PLAN_COPY_TOLERANCE: f64 = 1e-6;
/// Bundan az kayıtla medyan / MAD güvenilmez; aykırı ayıklama yapılmaz.
const MIN_SAMPLES_FOR_TRIM: usize = 5;
/// Normal dağılımda MAD'i standart sapmaya çeviren katsayı.
const MAD_TO_SIGMA: f64 = 1.4826;

fn median(xs: &[f64]) -> f64 {
    if xs.is_empty() {
        return 0.0;
    }
    let mut v = xs.to_vec();
    v.sort_by(|a, b| a.total_cmp(b));
    let n = v.len();
    if n % 2 == 1 { v[n / 2] } else { 0.5 * (v[n / 2 - 1] + v[n / 2]) }
}

/// Geçmiş oranlarını (gerçekleşen / planlanan) ayıkla.
///
/// 1. `drop_plan_copies` açıksa oranı 1 olan kayıtlar atılır.
/// 2. Kalanlarda log ölçekte medyan ve MAD bulunur; medyandan `trim_k · σ̂` uzak kayıt atılır.
///    Log ölçek, çünkü oran çarpımsal: 0.5 ile 2.0 medyandan eşit uzaktır.
///
/// Döndürür: (kalan oranlar, atılan kayıt sayısı).
pub fn clean_ratios(ratios: &[f64], cfg: &Config) -> (Vec<f64>, usize) {
    let informative: Vec<f64> = if cfg.drop_plan_copies {
        ratios.iter().copied().filter(|r| (r - 1.0).abs() > PLAN_COPY_TOLERANCE).collect()
    } else {
        ratios.to_vec()
    };
    if informative.len() < MIN_SAMPLES_FOR_TRIM || !(cfg.trim_k > 0.0) {
        let dropped = ratios.len() - informative.len();
        return (informative, dropped);
    }
    let logs: Vec<f64> = informative.iter().map(|r| r.ln()).collect();
    let m = median(&logs);
    let deviations: Vec<f64> = logs.iter().map(|x| (x - m).abs()).collect();
    let sigma = MAD_TO_SIGMA * median(&deviations);
    let kept: Vec<f64> = if sigma > 0.0 {
        let limit = cfg.trim_k * sigma;
        informative
            .iter()
            .zip(&logs)
            .filter(|(_, l)| (**l - m).abs() <= limit)
            .map(|(r, _)| *r)
            .collect()
    } else {
        // Kayıtların yarısından fazlası aynı oranda: ölçek yok, ayıklama yapılmaz.
        informative
    };
    let dropped = ratios.len() - kept.len();
    (kept, dropped)
}

/// Geçmişten profil öğren: önce ayıkla ([`clean_ratios`]), sonra öncüle büzülmüş tahmin.
pub fn estimate_profiles(snapshot: &PlantSnapshot, cfg: &Config) -> Vec<ServiceProfile> {
    let index: HashMap<&str, usize> =
        snapshot.work_centers.iter().enumerate().map(|(i, w)| (w.id.0.as_str(), i)).collect();
    let mut ratios: Vec<Vec<f64>> = vec![Vec::new(); snapshot.work_centers.len()];
    for h in &snapshot.history {
        if let Some(&j) = index.get(h.work_center.0.as_str()) {
            ratios[j].push(h.actual_hours / h.planned_hours);
        }
    }
    let k = cfg.prior_strength.max(0.0);
    ratios
        .iter()
        .map(|raw| {
            let (r, excluded) = clean_ratios(raw, cfg);
            let n = r.len() as f64;
            if r.is_empty() {
                return ServiceProfile { multiplier: 1.0, scv: cfg.prior_scv, samples: 0, excluded };
            }
            let mean = r.iter().sum::<f64>() / n;
            let scv_raw = if r.len() >= 2 {
                let var = r.iter().map(|x| (x - mean).powi(2)).sum::<f64>() / (n - 1.0);
                var / (mean * mean)
            } else {
                cfg.prior_scv
            };
            ServiceProfile {
                multiplier: (n * mean + k) / (n + k),
                scv: (n * scv_raw + k * cfg.prior_scv) / (n + k),
                samples: r.len(),
                excluded,
            }
        })
        .collect()
}

#[derive(Clone)]
struct Arrival {
    order: usize,
    service: f64,
    planned: f64,
    scv_in: f64,
    /// İş şu an (t ≤ 0) zaten iş merkezinde: kuyrukta ya da işlemde. Kova boyunca gelen
    /// akışa değil, başlangıç durumuna (sistemdeki iş sayısı) eklenir.
    at_start: bool,
}

struct Pass {
    /// [wc][bucket]
    arrivals: Vec<Vec<Vec<Arrival>>>,
    finishes: Vec<f64>,
}

fn bucket_of(t: f64, bh: f64) -> usize {
    (t.max(0.0) / bh).floor() as usize
}

/// Siparişleri rotaları boyunca ilerlet. `wq` bekleme ızgarası (açık saat), `cd2` çıkış SCV ızgarası.
fn route_pass(
    snap: &PlantSnapshot,
    index: &HashMap<&str, usize>,
    mult: &[f64],
    wq: &[Vec<f64>],
    cd2: &[Vec<f64>],
    cfg: &Config,
) -> Pass {
    let nw = snap.work_centers.len();
    let nb = cfg.horizon_buckets;
    let mut arrivals = vec![vec![Vec::new(); nb]; nw];
    let mut finishes = Vec::with_capacity(snap.orders.len());
    for (oi, order) in snap.orders.iter().enumerate() {
        let mut t = order.release;
        let mut prev: Option<(usize, usize)> = None;
        for op in &order.operations {
            let j = index[op.work_center.0.as_str()];
            let cal = &snap.work_centers[j].calendar;
            let service = op.planned_hours * mult[j];
            if snap.work_centers[j].infinite {
                // Sonsuz kapasite (fason): kuyruk yok, yalnız teslim süresi. Izgaraya girmez.
                // Sonraki istasyonun geliş SCV'si serbest bırakmanınki olur: sonsuz sunuculu
                // istasyonun (M/G/∞) çıkışı Poisson'a yakındır.
                t = cal.advance(t, service);
                prev = None;
                continue;
            }
            let b = bucket_of(t, cfg.bucket_hours);
            let scv_in = match prev {
                Some((pj, pb)) if pb < nb => cd2[pj][pb],
                _ => cfg.release_scv,
            };
            let wait = if b < nb {
                arrivals[j][b].push(Arrival {
                    order: oi,
                    service,
                    planned: op.planned_hours,
                    scv_in,
                    at_start: t <= 0.0,
                });
                wq[j][b]
            } else {
                0.0
            };
            let start = cal.advance(t, wait);
            let finish = cal.advance(start, service);
            prev = Some((j, b));
            t = finish;
        }
        finishes.push(t);
    }
    Pass { arrivals, finishes }
}

/// Izgarayı hesapla. Kovadan kovaya taşınan durum: sistemdeki beklenen iş sayısı (PSFFA).
fn compute_grid(
    snap: &PlantSnapshot,
    profiles: &[ServiceProfile],
    pass: &Pass,
    tau_ref: &[f64],
    cfg: &Config,
) -> Vec<Vec<Cell>> {
    const STEPS: usize = 32;
    let nb = cfg.horizon_buckets;
    let bh = cfg.bucket_hours;
    snap.work_centers
        .iter()
        .enumerate()
        .map(|(j, wc)| {
            let c = wc.machines;
            let cf = c as f64;
            let mut x = 0.0; // sistemdeki beklenen iş sayısı
            let mut last_ca2 = cfg.release_scv;
            let mut last_cd2 = cfg.release_scv;
            (0..nb)
                .map(|t| {
                    let arr = &pass.arrivals[j][t];
                    let open = wc.calendar.open_hours(t as f64 * bh, (t + 1) as f64 * bh);
                    let cap = cf * open;
                    let n = arr.len();
                    let work: f64 = arr.iter().map(|a| a.service).sum();
                    let planned: f64 = arr.iter().map(|a| a.planned).sum();
                    let ca2 = if n > 0 {
                        arr.iter().map(|a| a.scv_in).sum::<f64>() / n as f64
                    } else {
                        last_ca2
                    };
                    let jobs: Vec<(f64, f64)> = arr.iter().map(|a| (a.service, profiles[j].scv)).collect();
                    let cs2 = if n > 0 { queue::mixture_scv(&jobs) } else { profiles[j].scv };
                    let tau = if n > 0 { work / n as f64 } else { tau_ref[j] };
                    let v = ((ca2 + cs2) / 2.0).max(1e-3);
                    // Şu an iş merkezinde olan işler kova boyunca gelmez, kova başında oradadır.
                    // Onları akışa (λ) katmak, mevcut kuyruğu bütün kovaya yayıp yok sayardı.
                    let n_start = arr.iter().filter(|a| a.at_start).count();
                    let n_flow = n - n_start;
                    let x0 = x + n_start as f64;
                    let lq_start = (x0 - cf * queue::rho_from_l(x0, c, v)).max(0.0);
                    let mut cell = Cell {
                        open_hours: open,
                        arrivals: n,
                        work_hours: work,
                        capacity_hours: cap,
                        backlog_in: lq_start * tau,
                        ca2,
                        cs2,
                        crp_load: if cap > 0.0 { planned / cap + 0.0 } else { 0.0 },
                        ..Default::default()
                    };
                    if cap <= 0.0 {
                        // kapalı vardiya: kimse işlenmez, gelen herkes sıraya girer
                        x = x0 + n_flow as f64;
                        cell.wq_hours = (x0 + n_flow as f64 / 2.0) * tau / cf;
                        cell.cd2 = last_cd2;
                    } else {
                        let lambda = n_flow as f64 / open;
                        let (x1, lq_avg, rho_avg) = queue::psffa_bucket(x0, lambda, tau, c, v, open, STEPS);
                        x = x1;
                        cell.rho = work / cap;
                        cell.wq_hours = if n > 0 { lq_avg * tau / (cf * rho_avg.max(1e-6)) } else { 0.0 };
                        cell.cd2 = queue::departure_scv(rho_avg, c, ca2, cs2);
                        last_cd2 = cell.cd2;
                    }
                    let lq_end = (x - cf * queue::rho_from_l(x, c, v)).max(0.0);
                    cell.backlog_out = lq_end * tau;
                    cell.wq_ratio = if tau_ref[j] > 0.0 { cell.wq_hours / tau_ref[j] } else { 0.0 };
                    last_ca2 = ca2;
                    cell
                })
                .collect()
        })
        .collect()
}

fn is_alarm(cell: &Cell, theta: f64) -> bool {
    cell.open_hours > 0.0 && cell.arrivals > 0 && cell.wq_ratio > theta
}

/// Kovaya gelen iş kapasiteyi aşıyor mu (ρ > 1)
fn is_overloaded(cell: &Cell) -> bool {
    cell.open_hours > 0.0 && cell.rho > 1.0
}

/// Ana giriş noktası.
pub fn forecast(snap: &PlantSnapshot, cfg: &Config) -> Result<Forecast, ForecastError> {
    snap.validate().map_err(ForecastError::Invalid)?;
    if !(cfg.bucket_hours.is_finite() && cfg.bucket_hours > 0.0) {
        return Err(ForecastError::BadConfig("bucket_hours > 0 olmalı"));
    }
    if cfg.horizon_buckets == 0 || cfg.horizon_buckets > 100_000 {
        return Err(ForecastError::BadConfig("horizon_buckets 1..100000 olmalı"));
    }
    if !(cfg.theta.is_finite() && cfg.theta > 0.0) {
        return Err(ForecastError::BadConfig("theta > 0 olmalı"));
    }

    let nw = snap.work_centers.len();
    let nb = cfg.horizon_buckets;
    let index: HashMap<&str, usize> =
        snap.work_centers.iter().enumerate().map(|(i, w)| (w.id.0.as_str(), i)).collect();
    let profiles = estimate_profiles(snap, cfg);
    let mult: Vec<f64> = profiles.iter().map(|p| p.multiplier).collect();

    // τ_ref: iş merkezinin ufuktaki ortalama işlem süresi
    let mut tau_sum = vec![0.0; nw];
    let mut tau_n = vec![0usize; nw];
    for o in &snap.orders {
        for op in &o.operations {
            let j = index[op.work_center.0.as_str()];
            tau_sum[j] += op.planned_hours * mult[j];
            tau_n[j] += 1;
        }
    }
    let tau_ref: Vec<f64> = (0..nw)
        .map(|j| if tau_n[j] > 0 { tau_sum[j] / tau_n[j] as f64 } else { 1.0 })
        .collect();

    let mut wq = vec![vec![0.0; nb]; nw];
    let mut cd2 = vec![vec![cfg.release_scv; nb]; nw];

    // CRP taban çizgisi: planlı süre, bekleme yok
    let ones = vec![1.0; nw];
    let crp_pass = route_pass(snap, &index, &ones, &wq, &cd2, cfg);
    let crp_load: Vec<Vec<f64>> = (0..nw)
        .map(|j| {
            let wc = &snap.work_centers[j];
            (0..nb)
                .map(|t| {
                    let cap = wc.machines as f64
                        * wc.calendar.open_hours(t as f64 * cfg.bucket_hours, (t + 1) as f64 * cfg.bucket_hours);
                    let p: f64 = crp_pass.arrivals[j][t].iter().map(|a| a.planned).sum();
                    if cap > 0.0 { p / cap + 0.0 } else { 0.0 }
                })
                .collect()
        })
        .collect();

    let mut iterations = 0;
    let mut converged = false;
    let mut pass;
    let mut grid;
    loop {
        iterations += 1;
        pass = route_pass(snap, &index, &mult, &wq, &cd2, cfg);
        grid = compute_grid(snap, &profiles, &pass, &tau_ref, cfg);
        let mut diff: f64 = 0.0;
        for j in 0..nw {
            for t in 0..nb {
                let new = grid[j][t].wq_hours;
                let upd = cfg.damping * wq[j][t] + (1.0 - cfg.damping) * new;
                diff = diff.max((upd - wq[j][t]).abs());
                wq[j][t] = upd;
                cd2[j][t] = grid[j][t].cd2;
            }
        }
        if diff < cfg.tolerance_hours {
            converged = true;
            break;
        }
        if iterations >= cfg.max_iterations {
            break;
        }
    }
    for j in 0..nw {
        for t in 0..nb {
            grid[j][t].crp_load = crp_load[j][t];
        }
    }

    // --- uyarı bölümleri ---
    let bh = cfg.bucket_hours;
    let mut alerts = Vec::new();
    for j in 0..nw {
        let mut t = 0;
        while t < nb {
            if !is_alarm(&grid[j][t], cfg.theta) {
                t += 1;
                continue;
            }
            let start = t;
            let mut end = t;
            let mut peak = t;
            let mut backlog = false;
            let mut contrib: HashMap<usize, f64> = HashMap::new();
            let mut crp_first = None;
            let mut max_rho: f64 = 0.0;
            while t < nb {
                let cell = &grid[j][t];
                if cell.open_hours > 0.0 {
                    if !is_alarm(cell, cfg.theta) {
                        break;
                    }
                    end = t;
                    if cell.wq_ratio > grid[j][peak].wq_ratio {
                        peak = t;
                    }
                    backlog |= is_overloaded(cell);
                    max_rho = max_rho.max(cell.rho);
                    if crp_first.is_none() && cell.crp_load > 1.0 {
                        crp_first = Some(t);
                    }
                }
                for a in &pass.arrivals[j][t] {
                    *contrib.entry(a.order).or_default() += a.service;
                }
                t += 1;
            }
            let mut c: Vec<(usize, f64)> = contrib.into_iter().collect();
            c.sort_by(|a, b| b.1.total_cmp(&a.1));
            let p = &grid[j][peak];
            alerts.push(Alert {
                work_center: snap.work_centers[j].id.clone(),
                work_center_name: snap.work_centers[j].name.clone(),
                start_bucket: start,
                end_bucket: end,
                starts_in_hours: start as f64 * bh,
                peak_bucket: peak,
                peak_wq_hours: p.wq_hours,
                peak_ratio: p.wq_ratio,
                max_rho,
                kind: if backlog { AlertKind::Backlog } else { AlertKind::Queue },
                crp_first_bucket: crp_first,
                contributors: c
                    .into_iter()
                    .take(3)
                    .map(|(oi, w)| Contributor { order: snap.orders[oi].id.clone(), work_hours: w })
                    .collect(),
            });
        }
    }
    alerts.sort_by(|a, b| a.start_bucket.cmp(&b.start_bucket).then(b.peak_ratio.total_cmp(&a.peak_ratio)));

    // --- darboğaz kayması ---
    // Lider: komşu açık kovalarla yumuşatılmış Wq/τ'su en yüksek ve > 1 olan iş merkezi.
    // Gürültüye karşı histerezis: yeni lider 2 ardışık kova önde kalmalı.
    let smooth = |j: usize, t: usize| -> f64 {
        let lo = t.saturating_sub(1);
        let hi = (t + 1).min(nb - 1);
        let (mut s, mut k) = (0.0, 0.0);
        for u in lo..=hi {
            let c = &grid[j][u];
            if c.open_hours > 0.0 && c.arrivals > 0 {
                s += c.wq_ratio;
                k += 1.0;
            }
        }
        if k > 0.0 { s / k } else { 0.0 }
    };
    let leaders: Vec<Option<usize>> = (0..nb)
        .map(|t| {
            (0..nw)
                .map(|j| (j, smooth(j, t)))
                .filter(|&(_, r)| r > 1.0)
                .max_by(|a, b| a.1.total_cmp(&b.1))
                .map(|(j, _)| j)
        })
        .collect();
    let mut shifts = Vec::new();
    let mut current: Option<usize> = None;
    for t in 0..nb {
        let Some(l) = leaders[t] else { continue };
        if current == Some(l) {
            continue;
        }
        let persists = current.is_none() || leaders.get(t + 1).copied().flatten() == Some(l);
        if persists {
            shifts.push(BottleneckShift {
                bucket: t,
                at_hours: t as f64 * bh,
                from: current.map(|c| snap.work_centers[c].id.clone()),
                to: snap.work_centers[l].id.clone(),
            });
            current = Some(l);
        }
    }

    let orders = snap
        .orders
        .iter()
        .zip(&pass.finishes)
        .map(|(o, &f)| OrderOutlook {
            order: o.id.clone(),
            due: o.due,
            predicted_finish: f,
            late_hours: (f - o.due).max(0.0),
        })
        .collect();

    Ok(Forecast {
        config: cfg.clone(),
        work_centers: snap.work_centers.iter().map(|w| w.id.clone()).collect(),
        work_center_names: snap.work_centers.iter().map(|w| w.name.clone()).collect(),
        profiles,
        tau_ref,
        grid,
        alerts,
        shifts,
        orders,
        iterations,
        converged,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use onsezi_core::*;

    fn wc(id: &str, machines: u32) -> WorkCenter {
        WorkCenter {
            id: WorkCenterId(id.into()),
            name: id.into(),
            machines,
            calendar: ShiftCalendar::always(8.0),
            infinite: false,
        }
    }

    /// Kapasite aşılmadan (%90 civarı) kuyruk uyarısı çıkmalı; CRP sessiz kalmalı.
    #[test]
    fn warns_before_crp() {
        let mut orders = Vec::new();
        // tek makine, her vardiya 8 saat, iş başına 1 saat, saatte 0.9 iş → ρ ≈ 0.9
        for i in 0..300 {
            orders.push(Order {
                id: OrderId(format!("O{i}")),
                release: i as f64 / 0.9,
                due: i as f64 / 0.9 + 10.0,
                operations: vec![Operation { work_center: WorkCenterId("A".into()), planned_hours: 1.0 }],
            });
        }
        let snap = PlantSnapshot { work_centers: vec![wc("A", 1)], orders, history: vec![] };
        let f = forecast(&snap, &Config { horizon_buckets: 30, ..Default::default() }).unwrap();
        assert!(!f.alerts.is_empty(), "uyarı bekleniyordu");
        assert!(f.alerts.iter().all(|a| a.kind == AlertKind::Queue));
        assert!(f.alerts.iter().all(|a| a.crp_first_bucket.is_none()));
    }

    #[test]
    fn learns_multiplier_from_history() {
        let snap = PlantSnapshot {
            work_centers: vec![wc("A", 1)],
            orders: vec![],
            history: (0..100)
                .map(|_| HistoryRecord {
                    work_center: WorkCenterId("A".into()),
                    planned_hours: 2.0,
                    actual_hours: 2.4,
                })
                .collect(),
        };
        let p = estimate_profiles(&snap, &Config::default());
        assert!((p[0].multiplier - 1.18).abs() < 0.01);
    }

    fn rec(planned: f64, actual: f64) -> HistoryRecord {
        HistoryRecord { work_center: WorkCenterId("A".into()), planned_hours: planned, actual_hours: actual }
    }

    /// Birim hatası gibi aykırı kayıtlar ve planın kopyası olan kayıtlar profili bozmamalı.
    #[test]
    fn robust_profile_ignores_outliers_and_plan_copies() {
        // 90 gerçek kayıt: oran 1.200, 1.205, 1.210, 1.215, 1.220 (her birinden 18)
        let mut history: Vec<HistoryRecord> = (0..90).map(|i| rec(2.0, 2.4 + 0.01 * (i % 5) as f64)).collect();
        // 5 aykırı kayıt: oran 60
        history.extend((0..5).map(|_| rec(2.0, 120.0)));
        // 50 otomatik raporlama: oran tam 1
        history.extend((0..50).map(|_| rec(2.0, 2.0)));
        let snap = PlantSnapshot { work_centers: vec![wc("A", 1)], orders: vec![], history };
        let cfg = Config { prior_strength: 0.0, ..Default::default() };
        let p = estimate_profiles(&snap, &cfg);
        assert_eq!(p[0].samples, 90);
        assert_eq!(p[0].excluded, 55);
        assert!((p[0].multiplier - 1.21).abs() < 1e-9, "çarpan {}", p[0].multiplier);
        assert!(p[0].scv < 0.001, "scv {}", p[0].scv);

        // Ayıklama kapalıyken aynı veri çarpanı patlatır (eski davranış).
        let off = Config { prior_strength: 0.0, trim_k: 0.0, drop_plan_copies: false, ..Default::default() };
        let q = estimate_profiles(&snap, &off);
        assert_eq!(q[0].samples, 145);
        assert!(q[0].multiplier > 2.5, "çarpan {}", q[0].multiplier);
    }

    fn single_op_orders(n: usize, release: f64, hours: f64) -> Vec<Order> {
        (0..n)
            .map(|i| Order {
                id: OrderId(format!("O{i}")),
                release,
                due: 100.0,
                operations: vec![Operation { work_center: WorkCenterId("A".into()), planned_hours: hours }],
            })
            .collect()
    }

    /// Şu an (release = 0) bekleyen işler ilk kovanın başında kuyruktadır.
    #[test]
    fn jobs_present_now_start_as_queue() {
        let cfg = Config { horizon_buckets: 6, ..Default::default() };
        let now = PlantSnapshot { work_centers: vec![wc("A", 1)], orders: single_op_orders(6, 0.0, 1.0), history: vec![] };
        let f = forecast(&now, &cfg).unwrap();
        assert!(f.grid[0][0].backlog_in > 4.0, "backlog_in {}", f.grid[0][0].backlog_in);

        // Aynı işler yarım saat sonra serbest bırakılırsa kova boş başlar.
        let later = PlantSnapshot { work_centers: vec![wc("A", 1)], orders: single_op_orders(6, 0.5, 1.0), history: vec![] };
        let g = forecast(&later, &cfg).unwrap();
        assert!(g.grid[0][0].backlog_in.abs() < 1e-9, "backlog_in {}", g.grid[0][0].backlog_in);
    }

    /// Fason iş merkezinde 50 iş aynı anda bile beklemez; hepsi teslim süresi sonunda biter.
    #[test]
    fn infinite_work_center_has_no_queue() {
        let mut ext = wc("EXT", 1);
        ext.infinite = true;
        let orders = (0..50)
            .map(|i| Order {
                id: OrderId(format!("O{i}")),
                release: 0.0,
                due: 100.0,
                operations: vec![
                    Operation { work_center: WorkCenterId("EXT".into()), planned_hours: 10.0 },
                    Operation { work_center: WorkCenterId("A".into()), planned_hours: 0.1 },
                ],
            })
            .collect();
        let snap = PlantSnapshot { work_centers: vec![ext, wc("A", 1)], orders, history: vec![] };
        let f = forecast(&snap, &Config { horizon_buckets: 6, ..Default::default() }).unwrap();
        assert!(f.alerts.iter().all(|a| a.work_center.0 != "EXT"));
        assert!(f.grid[0].iter().all(|c| c.arrivals == 0));
        // 50 iş 10. saatte (2. kova) A'ya varır
        assert_eq!(f.grid[1][1].arrivals, 50);
        assert!(f.orders.iter().all(|o| o.predicted_finish >= 10.1 - 1e-9));
    }

    #[test]
    fn few_samples_are_not_trimmed() {
        let ratios = [1.0, 1.1, 50.0];
        let cfg = Config { drop_plan_copies: false, ..Default::default() };
        let (kept, dropped) = clean_ratios(&ratios, &cfg);
        assert_eq!(kept.len(), 3);
        assert_eq!(dropped, 0);
    }

    /// Belirlenimci lognormal örnek: LCG + Box–Muller (crate'e rastgele sayı bağımlılığı eklememek için).
    fn lognormal_samples(n: usize, sigma: f64) -> Vec<f64> {
        let mut state: u64 = 0x9E37_79B9_7F4A_7C15;
        let mut uniform = move || {
            state = state.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
            ((state >> 11) as f64 + 0.5) / (1u64 << 53) as f64
        };
        (0..n)
            .map(|_| {
                let z = (-2.0 * uniform().ln()).sqrt() * (2.0 * std::f64::consts::PI * uniform()).cos();
                (sigma * z).exp()
            })
            .collect()
    }

    #[test]
    fn clean_lognormal_history_is_not_trimmed() {
        // SCV = 1 olan temiz lognormal (σ_log = √ln 2). Varyansı kuyruk taşır; kuyruk atılmamalı.
        let ratios = lognormal_samples(2000, std::f64::consts::LN_2.sqrt());
        let (kept, dropped) = clean_ratios(&ratios, &Config::default());
        assert_eq!(dropped, 0);
        assert_eq!(kept.len(), ratios.len());

        // Eski eşik (3σ) aynı temiz veriden gerçek kayıt atıyordu: varsayılanın 6 olma nedeni.
        let old = Config { trim_k: 3.0, ..Default::default() };
        let (_, dropped_old) = clean_ratios(&ratios, &old);
        assert!(dropped_old > 0, "3σ temiz veride kayıt atmadı");
    }
}

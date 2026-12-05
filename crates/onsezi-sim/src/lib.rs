//! # onsezi-sim
//!
//! 1. **Sentetik senaryo üreteci**: tohumlu (seed), tekrarlanabilir bir tesis,
//!    sipariş defteri ve geçmiş üretir. Gizli "gerçek" süre profilleri vardır;
//!    algoritma bunları yalnızca geçmişten öğrenebilir.
//! 2. **Kesikli olay simülasyonu (DES)**: aynı senaryoyu çok sunuculu FIFO
//!    kuyruklar, vardiya takvimi ve lognormal işlem süreleriyle yüzlerce kez oynatır.
//!    Bu, tahmin için "yer gerçeği"dir (ground truth).

use onsezi_core::*;
use rand::rngs::StdRng;
use rand::{Rng, SeedableRng};
use rand_distr::{Distribution, Exp, LogNormal};
use serde::{Deserialize, Serialize};
use std::cmp::Ordering;
use std::collections::{BinaryHeap, HashMap, VecDeque};

/// Simülasyonun bildiği ama algoritmanın bilmediği gerçek süre profili.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TrueProfile {
    pub multiplier: f64,
    pub scv: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Scenario {
    pub snapshot: PlantSnapshot,
    /// work_centers ile aynı sırada
    pub truth: Vec<TrueProfile>,
    pub description: String,
}

#[derive(Debug, Clone)]
pub struct ScenarioParams {
    pub seed: u64,
    /// temel sipariş geliş hızı (sipariş/saat)
    pub base_rate: f64,
    /// siparişlerin serbest bırakıldığı süre (saat)
    pub release_window: f64,
    /// B ailesi talep artışı: (başlangıç, bitiş, çarpan)
    pub surge: (f64, f64, f64),
    pub history_per_wc: usize,
}

impl Default for ScenarioParams {
    fn default() -> Self {
        Self {
            seed: 1,
            base_rate: 1.3,
            release_window: 240.0,
            surge: (96.0, 168.0, 2.0),
            history_per_wc: 300,
        }
    }
}

fn wc(id: &str, name: &str, machines: u32, pattern: Vec<bool>) -> WorkCenter {
    WorkCenter {
        id: WorkCenterId(id.into()),
        name: name.into(),
        machines,
        calendar: ShiftCalendar { shift_hours: 8.0, pattern, intervals: Vec::new() },
        infinite: false,
    }
}

fn lognormal(mean: f64, scv: f64) -> LogNormal<f64> {
    let s2 = (1.0 + scv).ln();
    LogNormal::new(mean.ln() - s2 / 2.0, s2.sqrt()).expect("geçerli lognormal")
}

/// Kesikli imalat benzeri, sektörden bağımsız örnek tesis.
pub fn generate(params: &ScenarioParams) -> Scenario {
    let mut rng = StdRng::seed_from_u64(params.seed);
    let three = vec![true];
    let two = vec![true, true, false];
    let work_centers = vec![
        wc("WC-10", "Kesim", 2, three.clone()),
        wc("WC-20", "Büküm", 2, two.clone()),
        wc("WC-30", "Kaynak", 3, three.clone()),
        wc("WC-40", "Boya", 2, two.clone()),
        wc("WC-50", "Montaj", 2, two.clone()),
        wc("WC-60", "Kalite", 1, three.clone()),
    ];
    // ERP'deki planlı süreler iyimser; gerçek çarpanlar gizli.
    let truth = vec![
        TrueProfile { multiplier: 1.00, scv: 0.15 },
        TrueProfile { multiplier: 1.05, scv: 0.30 },
        TrueProfile { multiplier: 1.18, scv: 0.60 },
        TrueProfile { multiplier: 1.05, scv: 0.25 },
        TrueProfile { multiplier: 1.00, scv: 0.40 },
        TrueProfile { multiplier: 0.95, scv: 0.20 },
    ];
    // ürün aileleri: (pay, rota [(iş merkezi indeksi, planlı saat)])
    let families: [(&str, f64, Vec<(usize, f64)>); 3] = [
        ("A", 0.40, vec![(0, 1.0), (1, 1.5), (3, 1.0), (4, 2.0), (5, 0.5)]),
        ("B", 0.35, vec![(0, 0.8), (2, 2.5), (3, 1.2), (5, 0.5)]),
        ("C", 0.25, vec![(0, 1.2), (2, 1.8), (4, 1.5), (5, 0.4)]),
    ];

    let mut orders = Vec::new();
    let (s0, s1, sm) = params.surge;
    for (fname, share, route) in &families {
        // parçalı sabit hızlı Poisson süreci
        let mut t = 0.0;
        let mut k = 0;
        loop {
            let boost = if *fname == "B" && t >= s0 && t < s1 { sm } else { 1.0 };
            let rate = params.base_rate * share * boost;
            let dt = Exp::new(rate).unwrap().sample(&mut rng);
            // hız değişim sınırını geçerse sınırdan yeniden örnekle (hafızasızlık)
            let next = t + dt;
            let boundary = [s0, s1].into_iter().find(|&b| b > t && b < next);
            if let Some(b) = boundary {
                t = b;
                continue;
            }
            t = next;
            if t >= params.release_window {
                break;
            }
            k += 1;
            let ops: Vec<Operation> = route
                .iter()
                .map(|&(j, h)| Operation {
                    work_center: work_centers[j].id.clone(),
                    planned_hours: (h * rng.gen_range(0.7..1.3) * 100.0).round() / 100.0,
                })
                .collect();
            let total: f64 = ops.iter().map(|o| o.planned_hours).sum();
            orders.push(Order {
                id: OrderId(format!("{fname}-{k:04}")),
                release: (t * 100.0).round() / 100.0,
                due: ((t + total * 2.0 + 24.0) * 100.0).round() / 100.0,
                operations: ops,
            });
        }
    }
    orders.sort_by(|a, b| a.release.total_cmp(&b.release));

    let mut history = Vec::new();
    for (j, w) in work_centers.iter().enumerate() {
        let tp = &truth[j];
        for _ in 0..params.history_per_wc {
            let planned = (rng.gen_range(0.5..3.0) * 100.0f64).round() / 100.0;
            let actual = lognormal(planned * tp.multiplier, tp.scv).sample(&mut rng);
            history.push(HistoryRecord {
                work_center: w.id.clone(),
                planned_hours: planned,
                actual_hours: (actual * 1000.0).round() / 1000.0,
            });
        }
    }

    Scenario {
        snapshot: PlantSnapshot { work_centers, orders, history },
        truth,
        description: format!(
            "Sentetik tesis: 6 iş merkezi, 3 ürün ailesi, {:.0} saat serbest bırakma, \
             B ailesinde {:.0}-{:.0}. saatler arası x{:.1} talep artışı, seed={}",
            params.release_window, s0, s1, sm, params.seed
        ),
    }
}

// ---------------------------------------------------------------- DES

#[derive(Debug, Clone, Copy)]
enum EvKind {
    Arrive { order: usize, op: usize },
    Depart { wc: usize },
}

#[derive(Debug, Clone, Copy)]
struct Ev {
    t: f64,
    seq: u64,
    kind: EvKind,
}
impl PartialEq for Ev {
    fn eq(&self, o: &Self) -> bool {
        self.t == o.t && self.seq == o.seq
    }
}
impl Eq for Ev {}
impl Ord for Ev {
    fn cmp(&self, o: &Self) -> Ordering {
        // min-heap
        o.t.total_cmp(&self.t).then(o.seq.cmp(&self.seq))
    }
}
impl PartialOrd for Ev {
    fn partial_cmp(&self, o: &Self) -> Option<Ordering> {
        Some(self.cmp(o))
    }
}

/// Simülasyon sonuçları (replikasyon ortalamaları).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SimTruth {
    pub replications: usize,
    pub bucket_hours: f64,
    /// [wc][bucket] bu kovada gelen işlerin ortalama kuyruk beklemesi (açık saat)
    pub mean_wait: Vec<Vec<f64>>,
    /// [wc][bucket] replikasyon başına ortalama geliş sayısı
    pub mean_arrivals: Vec<Vec<f64>>,
    /// sipariş başına ortalama bitiş
    pub mean_finish: Vec<f64>,
    /// sipariş başına gecikme olasılığı
    pub late_probability: Vec<f64>,
}

pub fn simulate(
    snap: &PlantSnapshot,
    truth: &[TrueProfile],
    bucket_hours: f64,
    horizon_buckets: usize,
    replications: usize,
    seed: u64,
) -> SimTruth {
    let nw = snap.work_centers.len();
    let nb = horizon_buckets;
    let index: HashMap<&str, usize> =
        snap.work_centers.iter().enumerate().map(|(i, w)| (w.id.0.as_str(), i)).collect();
    let route: Vec<Vec<(usize, f64)>> = snap
        .orders
        .iter()
        .map(|o| o.operations.iter().map(|op| (index[op.work_center.0.as_str()], op.planned_hours)).collect())
        .collect();

    let mut wait_sum = vec![vec![0.0; nb]; nw];
    let mut wait_n = vec![vec![0usize; nb]; nw];
    let mut finish_sum = vec![0.0; snap.orders.len()];
    let mut late_n = vec![0usize; snap.orders.len()];

    for r in 0..replications {
        let mut rng = StdRng::seed_from_u64(seed.wrapping_add(r as u64 * 7919));
        let mut heap = BinaryHeap::new();
        let mut seq = 0u64;
        let push = |heap: &mut BinaryHeap<Ev>, t: f64, kind: EvKind, seq: &mut u64| {
            *seq += 1;
            heap.push(Ev { t, seq: *seq, kind });
        };
        for (oi, o) in snap.orders.iter().enumerate() {
            push(&mut heap, o.release, EvKind::Arrive { order: oi, op: 0 }, &mut seq);
        }
        let mut queues: Vec<VecDeque<(usize, usize, f64)>> = vec![VecDeque::new(); nw];
        let mut busy = vec![0u32; nw];

        while let Some(ev) = heap.pop() {
            let now = ev.t;
            let mut to_start: Option<(usize, usize, usize, f64)> = None; // wc, order, op, arr_t
            match ev.kind {
                EvKind::Arrive { order, op } => {
                    let j = route[order][op].0;
                    if busy[j] < snap.work_centers[j].machines {
                        to_start = Some((j, order, op, now));
                    } else {
                        queues[j].push_back((order, op, now));
                    }
                }
                EvKind::Depart { wc } => {
                    busy[wc] -= 1;
                    if let Some((o, op, at)) = queues[wc].pop_front() {
                        to_start = Some((wc, o, op, at));
                    }
                }
            }
            if let Some((j, order, op, arr_t)) = to_start {
                busy[j] += 1;
                let cal = &snap.work_centers[j].calendar;
                let b = (arr_t / bucket_hours).floor() as usize;
                if b < nb {
                    wait_sum[j][b] += cal.open_hours(arr_t, now);
                    wait_n[j][b] += 1;
                }
                let planned = route[order][op].1;
                let s = lognormal(planned * truth[j].multiplier, truth[j].scv).sample(&mut rng);
                let fin = cal.advance(now, s);
                push(&mut heap, fin, EvKind::Depart { wc: j }, &mut seq);
                if op + 1 < route[order].len() {
                    push(&mut heap, fin, EvKind::Arrive { order, op: op + 1 }, &mut seq);
                } else {
                    finish_sum[order] += fin;
                    if fin > snap.orders[order].due {
                        late_n[order] += 1;
                    }
                }
            }
        }
    }

    let rf = replications.max(1) as f64;
    SimTruth {
        replications,
        bucket_hours,
        mean_wait: (0..nw)
            .map(|j| (0..nb).map(|t| if wait_n[j][t] > 0 { wait_sum[j][t] / wait_n[j][t] as f64 } else { 0.0 }).collect())
            .collect(),
        mean_arrivals: (0..nw).map(|j| (0..nb).map(|t| wait_n[j][t] as f64 / rf).collect()).collect(),
        mean_finish: finish_sum.iter().map(|s| s / rf).collect(),
        late_probability: late_n.iter().map(|&n| n as f64 / rf).collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scenario_is_valid_and_deterministic() {
        let a = generate(&ScenarioParams::default());
        let b = generate(&ScenarioParams::default());
        a.snapshot.validate().unwrap();
        assert_eq!(a.snapshot.orders.len(), b.snapshot.orders.len());
        assert!(a.snapshot.orders.len() > 200);
    }

    #[test]
    fn mm1_sanity() {
        // tek makine, ρ = 0.8, üstel süreler → ortalama bekleme ≈ 4 saat
        let w = wc("A", "A", 1, vec![true]);
        let mut rng = StdRng::seed_from_u64(1);
        let mut t = 0.0;
        let mut orders = Vec::new();
        for i in 0..20000 {
            t += Exp::new(0.8).unwrap().sample(&mut rng);
            orders.push(Order {
                id: OrderId(format!("{i}")),
                release: t,
                due: t + 100.0,
                operations: vec![Operation { work_center: w.id.clone(), planned_hours: 1.0 }],
            });
        }
        let snap = PlantSnapshot { work_centers: vec![w], orders, history: vec![] };
        let nb = (t / 8.0) as usize;
        let s = simulate(&snap, &[TrueProfile { multiplier: 1.0, scv: 1.0 }], 8.0, nb, 1, 3);
        let tot: f64 = (0..nb).map(|b| s.mean_wait[0][b] * s.mean_arrivals[0][b]).sum();
        let n: f64 = s.mean_arrivals[0].iter().sum();
        let avg = tot / n;
        assert!((avg - 4.0).abs() < 0.6, "M/M/1 ortalama bekleme {avg}");
    }
}

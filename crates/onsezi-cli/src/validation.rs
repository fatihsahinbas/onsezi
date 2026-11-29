//! Tahmini simülasyon yer gerçeğiyle karşılaştırır; CRP (%100 kuralı) taban çizgisidir.

use onsezi_darbogaz::Forecast;
use onsezi_sim::SimTruth;
use serde::Serialize;

#[derive(Debug, Clone, Default, Serialize)]
pub struct Confusion {
    pub tp: usize,
    pub fp: usize,
    pub fn_: usize,
    pub tn: usize,
    pub precision: f64,
    pub recall: f64,
    pub f1: f64,
}

impl Confusion {
    fn add(&mut self, pred: bool, truth: bool) {
        match (pred, truth) {
            (true, true) => self.tp += 1,
            (true, false) => self.fp += 1,
            (false, true) => self.fn_ += 1,
            (false, false) => self.tn += 1,
        }
    }
    fn finish(&mut self) {
        let p = self.tp as f64 / (self.tp + self.fp).max(1) as f64;
        let r = self.tp as f64 / (self.tp + self.fn_).max(1) as f64;
        self.precision = p;
        self.recall = r;
        self.f1 = if p + r > 0.0 { 2.0 * p * r / (p + r) } else { 0.0 };
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct WcLead {
    pub work_center: String,
    pub name: String,
    pub sim_first: Option<usize>,
    pub onsezi_first: Option<usize>,
    pub crp_first: Option<usize>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Validation {
    pub replications: usize,
    pub forecast_ms: f64,
    pub simulation_ms: f64,
    pub cells_evaluated: usize,
    pub onsezi: Confusion,
    pub crp: Confusion,
    /// simülasyonda gerçekten darboğaz olan hücre sayısı
    pub true_alarm_cells: usize,
    /// CRP'nin kaçırıp ÖNSEZİ'nin yakaladığı gerçek darboğaz hücreleri
    pub caught_crp_missed: usize,
    pub mae_wait_hours: f64,
    pub mean_sim_wait_hours: f64,
    pub per_wc: Vec<WcLead>,
    pub late_predicted: usize,
    pub late_sim: usize,
    pub late_agree: usize,
    pub orders: usize,
    /// [wc][bucket] simülasyondaki bekleme / τ
    pub sim_ratio: Vec<Vec<f64>>,
}

pub fn validate(
    f: &Forecast,
    sim: &SimTruth,
    forecast_ms: f64,
    simulation_ms: f64,
) -> Validation {
    let theta = f.config.theta;
    let nw = f.grid.len();
    let nb = f.config.horizon_buckets;
    let mut on = Confusion::default();
    let mut crp = Confusion::default();
    let mut abs_err = 0.0;
    let mut sim_wait = 0.0;
    let mut cells = 0;
    let mut true_cells = 0;
    let mut caught = 0;
    let mut per_wc = Vec::new();
    let mut sim_ratio = vec![vec![0.0; nb]; nw];
    for j in 0..nw {
        let (mut sf, mut of, mut cf) = (None, None, None);
        for t in 0..nb {
            let c = &f.grid[j][t];
            sim_ratio[j][t] = sim.mean_wait[j][t] / f.tau_ref[j];
            if c.open_hours <= 0.0 || sim.mean_arrivals[j][t] < 0.5 {
                continue;
            }
            cells += 1;
            let truth = sim_ratio[j][t] > theta;
            let p_on = c.arrivals > 0 && c.wq_ratio > theta;
            let p_crp = c.crp_load > 1.0;
            on.add(p_on, truth);
            crp.add(p_crp, truth);
            true_cells += truth as usize;
            caught += (truth && p_on && !p_crp) as usize;
            abs_err += (c.wq_hours - sim.mean_wait[j][t]).abs();
            sim_wait += sim.mean_wait[j][t];
            if truth && sf.is_none() { sf = Some(t); }
            if p_on && of.is_none() { of = Some(t); }
            if p_crp && cf.is_none() { cf = Some(t); }
        }
        per_wc.push(WcLead {
            work_center: f.work_centers[j].0.clone(),
            name: f.work_center_names[j].clone(),
            sim_first: sf,
            onsezi_first: of,
            crp_first: cf,
        });
    }
    on.finish();
    crp.finish();
    let mut lp = 0;
    let mut ls = 0;
    let mut agree = 0;
    for (i, o) in f.orders.iter().enumerate() {
        let p = o.late_hours > 0.0;
        let s = sim.late_probability[i] > 0.5;
        lp += p as usize;
        ls += s as usize;
        agree += (p == s) as usize;
    }
    Validation {
        replications: sim.replications,
        forecast_ms,
        simulation_ms,
        cells_evaluated: cells,
        onsezi: on,
        crp,
        true_alarm_cells: true_cells,
        caught_crp_missed: caught,
        mae_wait_hours: abs_err / cells.max(1) as f64,
        mean_sim_wait_hours: sim_wait / cells.max(1) as f64,
        per_wc,
        late_predicted: lp,
        late_sim: ls,
        late_agree: agree,
        orders: f.orders.len(),
        sim_ratio,
    }
}

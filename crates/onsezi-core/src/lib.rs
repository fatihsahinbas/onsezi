//! # onsezi-core
//!
//! ÖNSEZİ serisinin ortak, sektörden bağımsız ERP domain modeli.
//!
//! Zaman ekseni: `0.0` = şu an (snapshot anı). Bütün süreler saat (`Hours`).
//! IFS, SAP, Logo vb. her ERP bu modele bir adaptörle çevrilir; algoritmalar
//! ERP'yi değil bu modeli tanır.

use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::fmt;

/// Saat cinsinden süre veya zaman noktası (0 = snapshot anı).
pub type Hours = f64;

#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct WorkCenterId(pub String);

#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct OrderId(pub String);

impl fmt::Display for WorkCenterId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}
impl fmt::Display for OrderId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Tekrarlayan vardiya deseni. `pattern = [true, true, false]` → günde 2 vardiya çalışır.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ShiftCalendar {
    pub shift_hours: Hours,
    pub pattern: Vec<bool>,
}

impl ShiftCalendar {
    /// 7/24 çalışan takvim.
    pub fn always(shift_hours: Hours) -> Self {
        Self { shift_hours, pattern: vec![true] }
    }

    pub fn shift_index(&self, t: Hours) -> usize {
        (t.max(0.0) / self.shift_hours).floor() as usize
    }

    pub fn is_open_shift(&self, idx: usize) -> bool {
        self.pattern[idx % self.pattern.len()]
    }

    /// `[from, to)` aralığındaki açık (çalışılabilir) saat.
    pub fn open_hours(&self, from: Hours, to: Hours) -> Hours {
        if to <= from {
            return 0.0;
        }
        let mut t = from.max(0.0);
        let mut total = 0.0;
        while t < to {
            let idx = self.shift_index(t);
            let end = ((idx + 1) as f64 * self.shift_hours).min(to);
            if self.is_open_shift(idx) {
                total += end - t;
            }
            if end <= t {
                break; // sayısal güvenlik
            }
            t = end;
        }
        total
    }

    /// `start` anından itibaren yalnızca açık saatlerde `work` saat iş tüketir;
    /// bitiş duvar saatini döndürür (vardiya dışı zaman atlanır).
    pub fn advance(&self, start: Hours, work: Hours) -> Hours {
        let mut t = start.max(0.0);
        let mut left = work.max(0.0);
        if left == 0.0 {
            return t;
        }
        loop {
            let idx = self.shift_index(t);
            let end = (idx + 1) as f64 * self.shift_hours;
            if self.is_open_shift(idx) {
                let avail = end - t;
                if left <= avail {
                    return t + left;
                }
                left -= avail;
            }
            // sayısal güvenlik: kayan nokta yüzünden ilerleyemezsek bir sonraki vardiyaya atla
            t = if end > t { end } else { t + self.shift_hours };
        }
    }
}

/// İş merkezi (tezgah grubu, hat, istasyon...). `machines` = paralel eş makine sayısı.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WorkCenter {
    pub id: WorkCenterId,
    pub name: String,
    pub machines: u32,
    pub calendar: ShiftCalendar,
}

/// Rotadaki tek operasyon. `planned_hours` = ERP'deki planlı süre (hazırlık + işleme), tek makinede.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Operation {
    pub work_center: WorkCenterId,
    pub planned_hours: Hours,
}

/// İş emri / üretim siparişi. Operasyonlar sırayla yapılır.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Order {
    pub id: OrderId,
    /// Serbest bırakılma (atölyeye girme) zamanı.
    pub release: Hours,
    /// Teslim / termin zamanı.
    pub due: Hours,
    pub operations: Vec<Operation>,
}

/// Geçmişte tamamlanmış bir operasyonun planlanan / gerçekleşen süresi.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HistoryRecord {
    pub work_center: WorkCenterId,
    pub planned_hours: Hours,
    pub actual_hours: Hours,
}

/// Algoritmaların girdisi: belirli bir andaki tesis görüntüsü.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PlantSnapshot {
    pub work_centers: Vec<WorkCenter>,
    pub orders: Vec<Order>,
    #[serde(default)]
    pub history: Vec<HistoryRecord>,
}

/// Girdi sınırları (kötü niyetli / bozuk dosyaya karşı).
pub const MAX_WORK_CENTERS: usize = 10_000;
pub const MAX_ORDERS: usize = 2_000_000;
pub const MAX_OPS_PER_ORDER: usize = 1_000;
pub const MAX_HISTORY: usize = 5_000_000;

#[derive(Debug, Clone, PartialEq)]
pub enum ValidationError {
    Empty(&'static str),
    TooMany(&'static str, usize),
    DuplicateWorkCenter(String),
    BadWorkCenter(String, &'static str),
    UnknownWorkCenter { order: String, work_center: String },
    BadOrder(String, &'static str),
    BadHistory(usize, &'static str),
}

impl fmt::Display for ValidationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        use ValidationError::*;
        match self {
            Empty(what) => write!(f, "boş: {what}"),
            TooMany(what, max) => write!(f, "çok fazla {what} (sınır {max})"),
            DuplicateWorkCenter(id) => write!(f, "tekrarlanan iş merkezi: {id}"),
            BadWorkCenter(id, why) => write!(f, "geçersiz iş merkezi {id}: {why}"),
            UnknownWorkCenter { order, work_center } => {
                write!(f, "sipariş {order} bilinmeyen iş merkezine gidiyor: {work_center}")
            }
            BadOrder(id, why) => write!(f, "geçersiz sipariş {id}: {why}"),
            BadHistory(i, why) => write!(f, "geçersiz geçmiş kaydı #{i}: {why}"),
        }
    }
}
impl std::error::Error for ValidationError {}

fn pos_finite(x: f64) -> bool {
    x.is_finite() && x > 0.0
}

impl PlantSnapshot {
    pub fn validate(&self) -> Result<(), ValidationError> {
        use ValidationError::*;
        if self.work_centers.is_empty() {
            return Err(Empty("work_centers"));
        }
        if self.work_centers.len() > MAX_WORK_CENTERS {
            return Err(TooMany("work_centers", MAX_WORK_CENTERS));
        }
        if self.orders.len() > MAX_ORDERS {
            return Err(TooMany("orders", MAX_ORDERS));
        }
        if self.history.len() > MAX_HISTORY {
            return Err(TooMany("history", MAX_HISTORY));
        }
        let mut ids = HashSet::new();
        for wc in &self.work_centers {
            if !ids.insert(wc.id.0.as_str()) {
                return Err(DuplicateWorkCenter(wc.id.0.clone()));
            }
            if wc.machines == 0 {
                return Err(BadWorkCenter(wc.id.0.clone(), "machines = 0"));
            }
            if !pos_finite(wc.calendar.shift_hours) {
                return Err(BadWorkCenter(wc.id.0.clone(), "shift_hours > 0 olmalı"));
            }
            if !wc.calendar.pattern.iter().any(|&b| b) {
                return Err(BadWorkCenter(wc.id.0.clone(), "takvimde hiç açık vardiya yok"));
            }
        }
        for o in &self.orders {
            if o.operations.is_empty() {
                return Err(BadOrder(o.id.0.clone(), "operasyon yok"));
            }
            if o.operations.len() > MAX_OPS_PER_ORDER {
                return Err(BadOrder(o.id.0.clone(), "çok fazla operasyon"));
            }
            if !(o.release.is_finite() && o.release >= 0.0) || !o.due.is_finite() {
                return Err(BadOrder(o.id.0.clone(), "release/due geçersiz"));
            }
            for op in &o.operations {
                if !ids.contains(op.work_center.0.as_str()) {
                    return Err(UnknownWorkCenter {
                        order: o.id.0.clone(),
                        work_center: op.work_center.0.clone(),
                    });
                }
                if !pos_finite(op.planned_hours) {
                    return Err(BadOrder(o.id.0.clone(), "planned_hours > 0 olmalı"));
                }
            }
        }
        for (i, h) in self.history.iter().enumerate() {
            if !ids.contains(h.work_center.0.as_str()) {
                return Err(BadHistory(i, "bilinmeyen iş merkezi"));
            }
            if !pos_finite(h.planned_hours) || !pos_finite(h.actual_hours) {
                return Err(BadHistory(i, "süreler > 0 olmalı"));
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn calendar_two_shifts() {
        let c = ShiftCalendar { shift_hours: 8.0, pattern: vec![true, true, false] };
        assert_eq!(c.open_hours(0.0, 24.0), 16.0);
        assert_eq!(c.open_hours(10.0, 30.0), 6.0 + 6.0);
        // 15. saatte başlayan 4 saatlik iş: 1 saat bugün, gece kapalı, ertesi gün 3 saat
        assert!((c.advance(15.0, 4.0) - 27.0).abs() < 1e-9);
        // kapalı vardiyada başlayan iş açılışı bekler
        assert!((c.advance(20.0, 1.0) - 25.0).abs() < 1e-9);
    }

    #[test]
    fn validation_catches_unknown_wc() {
        let p = PlantSnapshot {
            work_centers: vec![WorkCenter {
                id: WorkCenterId("A".into()),
                name: "A".into(),
                machines: 1,
                calendar: ShiftCalendar::always(8.0),
            }],
            orders: vec![Order {
                id: OrderId("O1".into()),
                release: 0.0,
                due: 10.0,
                operations: vec![Operation { work_center: WorkCenterId("B".into()), planned_hours: 1.0 }],
            }],
            history: vec![],
        };
        assert!(matches!(p.validate(), Err(ValidationError::UnknownWorkCenter { .. })));
    }
}

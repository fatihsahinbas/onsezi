//! Kuyruk teorisi yaklaşımları. Hepsi kapalı formül; simülasyon yok.

/// Sakasegawa (1977) G/G/c ortalama kuyrukta bekleme yaklaşımı.
/// c = 1 için Kingman (1961) VUT formülüne indirgenir: `τ · (ca²+cs²)/2 · ρ/(1-ρ)`.
///
/// * `rho` – kullanım oranı (0..1)
/// * `c`   – paralel makine sayısı
/// * `tau` – ortalama işlem süresi (saat)
/// * `ca2`, `cs2` – geliş ve işlem sürelerinin karesel değişim katsayısı (SCV)
pub fn wq_ggc(rho: f64, c: u32, tau: f64, ca2: f64, cs2: f64) -> f64 {
    if rho <= 0.0 || tau <= 0.0 {
        return 0.0;
    }
    let rho = rho.min(0.999_999);
    let c = c.max(1) as f64;
    let exponent = (2.0 * (c + 1.0)).sqrt() - 1.0;
    tau * (ca2 + cs2) / 2.0 * rho.powf(exponent) / (c * (1.0 - rho))
}

/// Whitt QNA (1983) çok sunuculu istasyon çıkış akışı SCV'si.
/// Bir istasyonun çıkışı bir sonrakinin girişidir; değişkenlik böyle zincir boyunca taşınır.
pub fn departure_scv(rho: f64, c: u32, ca2: f64, cs2: f64) -> f64 {
    let r2 = rho.clamp(0.0, 1.0).powi(2);
    let c = c.max(1) as f64;
    (1.0 + (1.0 - r2) * (ca2 - 1.0) + r2 * (cs2 - 1.0) / c.sqrt()).max(0.0)
}

/// Farklı ortalama ve SCV'ye sahip işlerin karışımının SCV'si.
/// Kovaya giren iş karışımı (kısa + uzun işler) da değişkenlik üretir; bunu da sayar.
pub fn mixture_scv(jobs: &[(f64, f64)]) -> f64 {
    if jobs.is_empty() {
        return 0.0;
    }
    let n = jobs.len() as f64;
    let m1: f64 = jobs.iter().map(|(m, _)| m).sum::<f64>() / n;
    let m2: f64 = jobs.iter().map(|(m, v)| m * m * (1.0 + v)).sum::<f64>() / n;
    if m1 <= 0.0 {
        return 0.0;
    }
    (m2 / (m1 * m1) - 1.0).max(0.0)
}

/// Sakasegawa'ya göre sistemdeki ortalama iş sayısı L(ρ) = cρ + Lq(ρ).
/// `v = (ca²+cs²)/2`. ρ'da monoton artandır.
pub fn l_stationary(rho: f64, c: u32, v: f64) -> f64 {
    let cf = c.max(1) as f64;
    let rho = rho.clamp(0.0, 0.999_999_999);
    let e = (2.0 * (cf + 1.0)).sqrt() - 1.0;
    cf * rho + rho.powf(e + 1.0) * v / (1.0 - rho)
}

/// L(ρ)'nin tersi: sistemde x iş varken "eşdeğer" kullanım oranı.
/// Korumalı Newton (köşeli aralık + ikiye bölme yedeği); `guess` ile sıcak başlatılır.
pub fn rho_from_l_warm(x: f64, c: u32, v: f64, guess: f64) -> f64 {
    if x <= 0.0 {
        return 0.0;
    }
    let cf = c.max(1) as f64;
    let e = (2.0 * (cf + 1.0)).sqrt() - 1.0;
    let (mut lo, mut hi) = (0.0f64, 1.0 - 1e-12);
    if l_stationary(hi, c, v) <= x {
        return hi;
    }
    let mut r = if guess > 0.0 && guess < 1.0 { guess } else { (x / (cf + x)).min(0.99) };
    for _ in 0..60 {
        let one = 1.0 - r;
        let f = cf * r + r.powf(e + 1.0) * v / one - x;
        if f.abs() <= 1e-10 * (1.0 + x) {
            return r;
        }
        if f < 0.0 { lo = r } else { hi = r }
        let d = cf + v * ((e + 1.0) * r.powf(e) * one + r.powf(e + 1.0)) / (one * one);
        let nr = r - f / d;
        r = if nr > lo && nr < hi { nr } else { 0.5 * (lo + hi) };
        if hi - lo < 1e-13 {
            break;
        }
    }
    r
}

pub fn rho_from_l(x: f64, c: u32, v: f64) -> f64 {
    rho_from_l_warm(x, c, v, -1.0)
}

/// PSFFA (Pointwise Stationary Fluid Flow Approximation, Wang ve ark. 1996) adımı.
///
/// Durum `x` = sistemdeki beklenen iş sayısı. `dx/dt = λ − c·μ·ρ̂(x)`; ρ̂(x), durağan
/// formülün tersidir. Kısa süreli aşırı yükte kuyruk anında "durağan" değere sıçramaz,
/// gerçekte olduğu gibi zamanla birikir; ρ ≥ 1 olunca çıkış c·μ ile sınırlanır (akışkan).
///
/// Döndürür: (kova sonu x, ortalama Lq, ortalama ρ̂)
pub fn psffa_bucket(x0: f64, lambda: f64, tau: f64, c: u32, v: f64, hours: f64, steps: usize) -> (f64, f64, f64) {
    let cf = c.max(1) as f64;
    let mu = 1.0 / tau.max(1e-9);
    let dt = hours / steps.max(1) as f64;
    let mut x = x0.max(0.0);
    let (mut lq_acc, mut rho_acc) = (0.0, 0.0);
    let mut r = -1.0;
    for _ in 0..steps.max(1) {
        r = rho_from_l_warm(x, c, v, r);
        lq_acc += (x - cf * r).max(0.0);
        rho_acc += r;
        x = (x + (lambda - cf * mu * r) * dt).max(0.0);
    }
    let n = steps.max(1) as f64;
    (x, lq_acc / n, rho_acc / n)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kingman_special_case() {
        // M/M/1: ca2 = cs2 = 1, ρ = 0.8, τ = 1 → Wq = 4
        assert!((wq_ggc(0.8, 1, 1.0, 1.0, 1.0) - 4.0).abs() < 1e-9);
    }

    #[test]
    fn hockey_stick() {
        let a = wq_ggc(0.80, 2, 1.0, 1.0, 0.5);
        let b = wq_ggc(0.95, 2, 1.0, 1.0, 0.5);
        assert!(b > 4.0 * a, "ρ 0.80→0.95 bekleme 4 kattan fazla artmalı");
    }

    #[test]
    fn psffa_converges_to_stationary() {
        // uzun süre sabit yükte PSFFA, durağan Lq'ya yaklaşmalı
        let (c, tau, rho, v) = (2u32, 1.0, 0.8, 1.0);
        let lambda = rho * c as f64 / tau;
        let (_, lq, _) = psffa_bucket(0.0, lambda, tau, c, v, 2000.0, 20000);
        let lq_ss = lambda * wq_ggc(rho, c, tau, 1.0, 1.0);
        assert!((lq - lq_ss).abs() / lq_ss < 0.1, "lq {lq} vs {lq_ss}");
    }

    #[test]
    fn psffa_short_overload_is_bounded() {
        // 8 saatlik %98 yük durağan değere sıçramamalı
        let (_, lq, _) = psffa_bucket(0.0, 0.98, 1.0, 1, 1.0, 8.0, 64);
        assert!(lq < 0.98 * wq_ggc(0.98, 1, 1.0, 1.0, 1.0) / 4.0);
    }

    #[test]
    fn inverse_roundtrip() {
        for &c in &[1u32, 2, 5] {
            for &rho in &[0.01, 0.3, 0.7, 0.95, 0.999] {
                let x = l_stationary(rho, c, 0.8);
                assert!((rho_from_l(x, c, 0.8) - rho).abs() < 1e-7);
            }
        }
    }

    #[test]
    fn mixture_of_equal_deterministic_jobs_is_zero() {
        assert!(mixture_scv(&[(2.0, 0.0), (2.0, 0.0)]) < 1e-12);
        assert!(mixture_scv(&[(1.0, 0.0), (3.0, 0.0)]) > 0.0);
    }
}

# ÖNSEZİ

ERP verisinden, sorun çıkmadan önce haber veren, açıklanabilir ve tamamen matematiksel algoritmalar. Rust ile yazıldı.

| # | Modül | Durum |
|---|-------|-------|
| 1 | `onsezi-darbogaz`: darboğaz kayması tahmini | ✅ |
| 2 | Süreç sapma olasılığı (yutucu Markov zinciri) | planlandı |
| 3 | Belge giriş denetimi (alan kombinasyonu olasılığı) | planlandı |
| 4 | BOM gecikme olasılığı (Clark yaklaşımı) | planlandı |

Bütün modüller aynı, sektörden bağımsız domain modelini (`onsezi-core`) kullanır. IFS, SAP, Logo veya başka bir ERP bu modele bir adaptörle çevrilir.

---

## 1. Darboğaz kayması tahmini

**Soru:** Önümüzdeki 14 günde hangi iş merkezinde, hangi vardiyada kuyruk patlayacak? Bunun sebebi hangi siparişler?

**Klasik yöntem (CRP):** Vardiyaya düşen planlı yük kapasiteye bölünür ve %100'ü geçerse uyarı verilir. Bu yaklaşımın iki zayıf yanı var:
1. Kuyruk %100'de değil, çok daha önce patlar. Kingman'ın gösterdiği gibi bekleme, kullanım oranıyla hiperbolik büyür.
2. ERP'deki planlı süreler genelde iyimserdir ve süre değişkenliği hiç hesaba katılmaz.

**ÖNSEZİ:** Makine sensör geçmişine değil, ERP'nin elindeki **gelecek** veriye bakar: serbest bırakılmış ve planlanmış iş emirleri, rotalar, vardiya takvimi ve gerçekleşen süre geçmişi.

1. Geçmişten her iş merkezi için süre çarpanı (gerçekleşen / planlanan) ve değişkenlik (SCV) öğrenilir. Önce geçmiş ayıklanır: planın birebir kopyası olan kayıtlar (otomatik raporlama) ve log ölçekte medyandan `6·σ̂` (MAD ile) uzak kayıtlar (birim hatası, kısmi raporlama) atılır. Az veri olan yerde değerler öncüle doğru çekilir.
2. Siparişler rotaları boyunca ilerletilir. Bir operasyonun bir iş merkezine geliş anı, bir önceki operasyonun tahmini bitişidir (bekleme + işlem, vardiya takvimine göre).
3. Her (iş merkezi, vardiya) hücresi için λ, ca² ve cs² hesaplanır. Kuyruk **PSFFA** ile zaman içinde ilerletilir: durağan Sakasegawa G/G/c formülünün tersi bir akışkan diferansiyel denklemine gömülür. Böylece kısa süreli yük kuyruğu hemen patlatmaz, süren yük patlatır. ρ ≥ 1 olduğunda birikim lineer büyür.
4. Çıkış değişkenliği Whitt QNA ile bir sonraki istasyona aktarılır.
5. Beklemeler değişince geliş zamanları da değişir, bu yüzden hesap yakınsayana kadar tekrarlanır (sabit nokta iterasyonu).
6. Çıktı: uyarı bölümleri (`Wq > θ·τ`), darboğaz kayması, en çok yük getiren siparişler ve gecikecek siparişler.

Formüllerin kendisi bilinen sonuçlar. Bu çalışmanın katkısı, bunları ERP sipariş defterinden ileriye bakan, zamanla değişen ve açıklamalı bir zincir halinde birleştirmesi.

### Doğrulama

Yer gerçeği için aynı sipariş defteri, algoritmanın bilmediği gerçek süre profilleriyle kesikli olay simülasyonunda (çok makineli FIFO, vardiya takvimi, lognormal süreler) 300 kez oynatıldı. Simülasyonda ortalama bekleme 3τ'yu geçen hücre "gerçek darboğaz" sayıldı. 20 farklı senaryodaki sonuçlar (`onsezi demo`):

| Yöntem | Kesinlik | Duyarlılık | F1 |
|---|---|---|---|
| **ÖNSEZİ** | 0,71 | 0,94 | **0,80** |
| Klasik CRP (%100 kuralı) | 0,35 | 0,31 | 0,32 |

Gerçek darboğaz hücrelerinin 421/656'sını CRP kaçırdı, ÖNSEZİ yakaladı. Tahmin yaklaşık 20 ms sürüyor.

**Dürüst not:** Simülasyon algoritmayla bazı varsayımları paylaşıyor (FIFO, rotalar, takvim). Bu yüzden bu sonuç yaklaşımın *matematiksel* kalitesini ölçüyor; gerçek tesis verisiyle doğrulama ayrıca yapılmalı.

### Sınırlar
- Sıralama kuralı FIFO kabul ediliyor; öncelik ya da hazırlık sırası optimizasyonu modellenmiyor.
- Her operasyon tek makinede yapılıyor; aynı iş merkezindeki makineler eş kabul ediliyor.
- Ufkun dışına düşen gelişler hesaba girmiyor.
- Kova içindeki gelişlerin düzgün dağıldığı varsayılıyor.

---

## Kurulum ve kullanım

Rust 1.75+ gerekir (https://rustup.rs).

```bash
cargo build --release
cargo test

# Demo: sentetik tesis + simülasyonla doğrulama + 20 senaryo kıyas + HTML rapor
./target/release/onsezi demo
# → onsezi-cikti/rapor.html, tahmin.json, dogrulama.json, senaryo.json

# Kendi verinle
./target/release/onsezi forecast --input examples/ornek-tesis.json --horizon 42 --theta 3
```

Windows: `target\release\onsezi.exe demo`

### Girdi formatı (`PlantSnapshot`)

Zaman `0` = şu an. Bütün süreler saat cinsinden. Örnek dosya: `examples/ornek-tesis.json`.

`release: 0` olan sipariş şu an atölyededir: ilk operasyonu iş merkezinde kuyrukta ya da işlemdedir ve kuyruğun başlangıç durumuna girer. Başlamış siparişte yalnız kalan operasyonları ver; işlemdeki operasyonun `planned_hours`'u kalan süresidir.

```json
{
  "work_centers": [{ "id": "WC-10", "name": "Kesim", "machines": 2,
                     "calendar": { "shift_hours": 8, "pattern": [true, true, false] } }],
  "orders": [{ "id": "SO-1", "release": 0, "due": 48,
               "operations": [{ "work_center": "WC-10", "planned_hours": 2.5 }] }],
  "history": [{ "work_center": "WC-10", "planned_hours": 2.0, "actual_hours": 2.3 }]
}
```

**Gerçek takvim (isteğe bağlı):** `calendar.intervals` ERP'deki açık aralıkları `[başlangıç, bitiş)` olarak taşır (saat, 0 = şu an; sıralı, çakışmasız; şu an süren vardiya için başlangıç eksi olabilir). Son aralığın bitişine kadar yalnız bu aralıklar açıktır, sonrasında `pattern` geçerlidir.

```json
"calendar": { "shift_hours": 8, "pattern": [true, true, false],
              "intervals": [[-2, 6], [8, 16], [56, 64]] }
```

**Fason / sonsuz kapasite (isteğe bağlı):** iş merkezinde `"infinite": true` kuyruğu kapatır. Operasyon takvime göre `planned_hours` (teslim süresi) kadar sürer, ızgaraya girmez ve uyarı üretmez.

### Kütüphane olarak

```rust
use onsezi_darbogaz::{forecast, Config};
let f = forecast(&snapshot, &Config::default())?;
for a in &f.alerts {
    println!("{} {} saat sonra, tepe {:.1}τ", a.work_center, a.starts_in_hours, a.peak_ratio);
}
```

## Kaynaklar
- Kingman, J. F. C. (1961). The single server queue in heavy traffic.
- Sakasegawa, H. (1977). An approximation formula Lq ≃ α·ρ^β/(1−ρ).
- Whitt, W. (1983). The Queueing Network Analyzer.
- Wang, W.-P., Tipper, D., Banerjee, S. (1996). A simple approximation for modeling nonstationary queues (PSFFA).
- Green, L., Kolesar, P. (1991). The pointwise stationary approximation for queues with nonstationary arrivals.
- Roser, C., Nakano, M., Tanaka, M. (2001/2002). Shifting bottleneck detection / active period method.

## Lisans
MIT

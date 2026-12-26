# Chester Island (v0.2.0)

Windows 10/11 için **%100 saf Rust** ile yazılmış, WebView içermeyen, ultra hafif **Açılır-Kapanır Üst Çentik (Dynamic Island)** ve **`Alt + Space` Hızlı Başlatıcı**.

Görev çubuğuna dokunmaz, telemetri veya internet bağlantısı kullanmaz; tüm veriler yalnızca bilgisayarında (`%APPDATA%\ChesterIsland\state.json`) saklanır.

## Kurulum

Doğrudan tek dosya kurulum sihirbazını çalıştır:

- `ChesterIsland-Setup.exe` (proje kökünde ve `chester-island\dist\ChesterIsland-Setup.exe` altında)

Kurulum sihirbazı:
- Çalışan eski sürümü otomatik kapatır ve `%LOCALAPPDATA%\Programs\ChesterIsland` altına kurar (yönetici izni gerekmez)
- Başlat Menüsü + (isteğe bağlı) Masaüstü kısayolu oluşturur
- (İsteğe bağlı) Windows başlangıcında otomatik açılma kaydı ekler
- Windows **Ayarlar → Yüklü Uygulamalar** altından tek tıkla kaldırma (`uninstall.exe --uninstall`) desteği kurar

## Özellikler & Kısayollar

- **`Alt + Space`** *(çakışmada yedek: **`Ctrl + Alt + Space`**)* — Hızlı Başlatıcı:
  - Yüklü uygulamalar (Başlat Menüsü + Microsoft Store / UWP)
  - Masaüstü, İndirilenler ve Belgeler dosya araması
  - Türkçe toleranslı fuzzy arama (`gorev` → `Görev Yöneticisi`)
  - Canlı hesap makinesi (`250 * 1.18`, `sqrt(144) + 2^3`)
  - Web kısayolları (`g sorgu`, `yt video`, doğrudan URL) ve sistem komutları
- **Açılır-Kapanır Üst Panel** (**`Alt + Shift + Space`** veya fareyi üst ortaya götür):
  - **Otomatik Gizle (varsayılan):** Kapalıyken ekranın en üst kenarında yalnızca `120 × 7 px` ince bir tutamaç çizgisi durur (tarayıcı sekmelerini kapatmaz). Fareyi üst kenara getirince veya `Alt + Shift + Space` basınca akıcı şekilde açılır; fare çıkınca ya da sağ üstteki **`▲` Kapat** butonuna basınca yukarı kapanır.
  - **Sabit Kompakt Bar Modu:** İstersen **Sistem** sekmesinden veya sistem tepsisi menüsünden sabit saat + CPU/RAM çubuğuna geçebilirsin.
  - **5 Modül:** Medya kontrolü (Windows SMTC), Pano geçmişi, Dosya rafı (sürükle-bırak + `Ctrl+V` kopyalama), Sistem & gerçek Windows ses kontrolü, Kalıcı Hızlı Not & Pomodoro sayacı.
- **Akıllı Sistem Entegrasyonu:** Tam ekran oyun/videoda otomatik gizlenir; sağ altta sistem tepsisi ikonu bulunur.

## Geliştirici Derleme Komutları

```powershell
# 1) Ana uygulamayı derle ve dist klasörüne kopyala
cargo build --release
Copy-Item target\release\chester-island.exe dist\chester-island.exe -Force

# 2) Setup.exe'yi derle
cargo build --release --manifest-path installer\Cargo.toml
Copy-Item installer\target\release\ChesterIsland-Setup.exe dist\ChesterIsland-Setup.exe -Force
```

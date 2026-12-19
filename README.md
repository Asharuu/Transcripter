<div align="center">

# Transcripter

### Native Windows desktop application for real-time dual-channel audio and meeting transcription powered by WASAPI and Google Gemini.

**Single standalone `3.94 MB` Windows binary (`Transcripter.exe`) — built in Rust 2024 with zero Python or runtime dependencies.**

[![Platform](https://img.shields.io/badge/Platform-Windows%2010%2F11%20x64-0078D6?style=flat-square)](Cargo.toml)
[![Stack](https://img.shields.io/badge/Rust-2024%20%7C%20eframe%2Fegui-DEA584?style=flat-square)](Cargo.toml)
[![Binary](https://img.shields.io/badge/Binary-3.94%20MB%20Standalone-10B981?style=flat-square)](Cargo.toml)
[![Tests](https://img.shields.io/badge/Tests-35%20Passing-22C55E?style=flat-square)](src/)
[![License](https://img.shields.io/badge/License-MIT-22C55E?style=flat-square)](LICENSE)

**[English](#english) · [Bahasa Indonesia](#bahasa-indonesia)**

<code>.\Transcripter.exe</code>

</div>

---

<a id="english"></a>
## English

**[Features](#en-features) · [Tutorial](#en-tutorial) · [Shortcuts & Config](#en-shortcuts) · [Architecture](#en-architecture) · [FAQ](#en-faq)**

<a id="en-features"></a>
### Features

| Category | Technical Details |
| :--- | :--- |
| **Dual-Channel WASAPI Capture** | Captures **Windows System Audio (WASAPI Loopback)** (`CH-02`) and **Physical Microphone** (`CH-01`) simultaneously on independent background threads via `wasapi`, with live per-channel RMS level meters and hot-selectable audio endpoints. |
| **Hardware Speaker Separation** | Local microphone input maps directly to `Speaker 1 (You)` and system loopback maps to `Speaker 2 (Remote)` — eliminating cross-speaker diarization guesswork. Both labels and RGB badge colors can be renamed and customized. |
| **Adaptive VAD & Pre-Roll** | Energy/RMS Voice Activity Detector (`AdaptiveVADSegmenter`) with a `300 ms` pre-roll ring buffer so initial syllables are never clipped, plus configurable pause threshold (`1.5 s`), min (`5.0 s`), max (`25.0 s`), and RMS energy threshold (`300.0`). |
| **Chronological Stream Sync** | Downmixes/resamples raw device streams to `16 kHz` 16-bit mono PCM, encodes WAV segments in memory with `hound`, and orders concurrent Mic/System STT responses chronologically via `StreamSynchronizer`. |
| **Gemini REST STT (ID / EN / Indoglish)** | Calls Google Gemini `v1beta/models/{model}:generateContent` directly over Windows Schannel TLS (`reqwest` + `base64` inline `audio/wav`). Supports `gemini-2.5-flash` (default), `gemini-2.5-flash-lite`, `gemini-2.5-pro`, `gemini-2.0-flash`, and `gemini-flash-latest` with verbatim Indonesian, English, and Indoglish code-switching prompts. |
| **Conservative AI Post-Processor** | Optional punctuation, capitalization, and obvious typo cleanup guarded by a `0.5x–1.5x` word-count divergence filter that rejects hallucinations or unintended summarization. |
| **Turn Merging & Session History** | Groups continuous utterances from the same speaker across short pauses into editable cards. Persists sessions in `%APPDATA%\Transcripter\sessions_index.json` with instant search, rename, delete, clipboard copy (`arboard`), and native `.md`/`.txt` export (`rfd`). |
| **Hybrid Meeting Auto-Detector** | Combines `sysinfo` process detection (`Zoom.exe`, `ms-teams.exe`, `Teams.exe`, `Discord.exe`, `CiscoCollabHost.exe`) with Win32 `EnumWindows` title scanning (Google Meet in Chrome/Edge/Brave/Firefox/Opera/Vivaldi, Teams, Zoom, Webex, Discord voice) to show a 1-click **Start Transcribe** banner with 15-second auto-dismiss and 30-minute snooze. |
| **Windows Native Integration** | Stores API keys encrypted via Win32 `CredWriteW` / `CredReadW` (Windows Credential Manager / DPAPI) with `GEMINI_API_KEY` and `.env` fallback. Includes Windows System Tray (`tray-icon`), Startup Apps registry toggle (`winreg`), AppUserModelID grouping, and Desktop/Start Menu shortcut creation. |

<a id="en-tutorial"></a>
### Tutorial & Usage

#### 1. Installation

- **Option A — Prebuilt Standalone Binary (Recommended):**
  Download or run `Transcripter.exe` directly from the repository root (or [Releases](../../releases)). No Python, Qt, or VC++ package installation is required.
  ```powershell
  .\Transcripter.exe
  ```

- **Option B — Build from Source (Rust 2024):**
  Requires [Rust](https://rustup.rs/) (edition 2024 toolchain) on Windows 10/11 64-bit.
  ```powershell
  git clone https://github.com/Asharuu/Transcripter.git
  cd Transcripter
  cargo test
  cargo build --release
  Copy-Item target\release\Transcripter.exe .\Transcripter.exe
  .\Transcripter.exe
  ```

#### 2. Basic Scenario (First Transcription)

1. Launch `.\Transcripter.exe`.
2. Click **SETTINGS** at the bottom of the left sidebar.
3. Paste your [Google AI Studio](https://aistudio.google.com/) Gemini API key, click **Test Connection** to verify quota and model access, then click **SAVE SETTINGS**.
   *(Alternatively, copy [`.env.example`](.env.example) to `.env` and set `GEMINI_API_KEY=...`.)*
4. Enable **CH-02 [System]** (loopback output), **CH-01 [Mic]**, or both in the device strip, and choose your preferred audio endpoints.
5. Enter a session title and click **▶ START**. Speak or play meeting audio — both live RMS meters respond independently and transcript cards appear as speech segments complete.
6. Click **⏸ PAUSE** to temporarily halt capture, **■ END** to flush pending audio and save the session to history, or **Export .md** / **Export .txt** to save anywhere on disk.

#### 3. Meeting Auto-Detection & System Tray Workflow

1. In **SETTINGS**, enable **Auto-detect active meetings**, **Launch Transcripter automatically at Windows startup**, and **Minimize to System Tray instead of exiting when closing window**.
2. Optionally click **Create Desktop Shortcut** or **Create Start Menu Shortcut** (or run `.\Transcripter.exe --install-shortcuts`).
3. Join a Google Meet, Microsoft Teams, Zoom, Webex, or Discord voice call. Transcripter detects the call and displays a banner with a 1-click **▶ START TRANSCRIBE** button.
4. Click **Speakers** in the workspace toolbar at any time to rename `Speaker 1 (You)` / `Speaker 2 (Remote)` and assign custom color badges.

#### 4. Cleanup / Uninstall Windows Integration

To remove Windows Startup registry keys, AppUserModelID metadata, shortcuts, Credential Manager entries, and `%APPDATA%\Transcripter`:
```powershell
powershell -ExecutionPolicy Bypass -File scripts\uninstall.ps1
```

<a id="en-shortcuts"></a>
### Shortcuts, CLI Flags & Configuration

| Shortcut / Flag | Scope | Action |
| :--- | :--- | :--- |
| `Ctrl + B` | In-App | Collapse or expand the left session history sidebar |
| `Esc` | In-App | Close open Settings, Speakers, Rename, or Delete modals |
| `--startup` / `--minimized` | CLI | Launch directly into the Windows System Tray without showing the window |
| `--install-shortcuts` | CLI | Register AppUserModelID and create Desktop + Start Menu shortcuts, then exit |

**Data & Config Locations (Windows):**
- Preferences JSON: `%APPDATA%\Transcripter\config.json`
- Session history index: `%APPDATA%\Transcripter\sessions_index.json`
- Auto-saved transcripts: `%APPDATA%\Transcripter\transcripts\*.md` and `*.txt`
- Encrypted API key: Windows Credential Manager generic target `TranscripterApp` (fallback: `GEMINI_API_KEY` env var or `.env`)

<a id="en-architecture"></a>
### Architecture & Performance

```mermaid
flowchart TD
    SYS["System Audio (WASAPI Loopback CH-02)"] --> CAP["Background WASAPI Capture Threads"]
    MIC["Physical Microphone (WASAPI Capture CH-01)"] --> CAP
    CAP --> SYNC["16kHz Mono PCM + RMS Level Meters"]
    SYNC --> VAD["AdaptiveVADSegmenter (300ms Pre-Roll + Pause/Max Cuts)"]
    VAD --> WAV["In-Memory WAV Encoder (hound) + Base64"]
    WAV --> STT["Gemini REST API (generateContent via reqwest/Schannel)"]
    STT --> POST["Conservative Post-Processor (0.5x-1.5x Guard)"]
    POST --> ORDER["StreamSynchronizer (Chronological Ordering)"]
    ORDER --> TURN["SpeakerTurnManager (Turn Merging, Colors, MD/TXT)"]
    TURN --> UI["eframe / egui Native Dashboard + System Tray"]
    DETECT["MeetingDetector (sysinfo + Win32 EnumWindows)"] --> UI
```

**Why it is built this way:**
- **Zero-bloat single binary (`3.94 MB`):** Migrated from an `~883 MB` Python + `.venv` + PySide6 stack to compiled Rust 2024 with `opt-level = "z"`, full LTO, `codegen-units = 1`, `strip = true`, and `panic = "abort"`.
- **Native Windows Schannel TLS:** Uses `reqwest` with `native-tls` instead of bundling OpenSSL, inheriting OS certificate trust while keeping binary size small.
- **Non-blocking WASAPI Loopback silence heartbeat:** Windows WASAPI loopback does not emit events while audio playback is silent. Capture threads wait `30 ms` per event and emit synthetic silence frames on timeout so the VAD pause timer always triggers cleanly without freezing.
- **Module layout:** [src/audio/](src/audio/) (WASAPI capture, device enumeration, synchronizer, VAD, meeting detector), [src/core/](src/core/) (config, Win32 DPAPI credentials, speaker turn manager, session storage, startup registry), [src/stt/](src/stt/) (Gemini REST client, conservative post-processor), [src/ui/](src/ui/) (`eframe`/`egui` dashboard, phosphor theme, `tray-icon`).

<a id="en-faq"></a>
### FAQ

- **Does Transcripter keep audio recordings on disk?**
  No. Raw PCM buffers and WAV payloads exist strictly in memory during transcription and are dropped immediately after the API response. Only text transcripts (`.md` / `.txt`) and JSON metadata are saved.
- **Where is my Gemini API key stored?**
  Encrypted in Windows Credential Manager (`CredWriteW` / DPAPI) under `TranscripterApp`. It is never stored in `config.json`.
- **Why does Windows Defender SmartScreen warn on unsigned executables?**
  `Transcripter.exe` is an open-source binary compiled locally without a commercial EV code-signing certificate. You can verify and build it directly from source with `cargo build --release`.
- **Which operating systems are supported?**
  Windows 10 and Windows 11 (64-bit), due to native WASAPI loopback, Win32 `EnumWindows`, DPAPI Credential Manager, and Registry Startup APIs.

---

<a id="bahasa-indonesia"></a>
## Bahasa Indonesia

**[Fitur Utama](#id-fitur) · [Tutorial](#id-tutorial) · [Shortcut & Konfigurasi](#id-shortcut) · [Arsitektur](#id-arsitektur) · [FAQ](#id-faq)**

<a id="id-fitur"></a>
### Fitur Utama

| Kategori | Detail Teknis |
| :--- | :--- |
| **Rekaman Dual-Channel WASAPI** | Menangkap **Audio Sistem Windows (WASAPI Loopback)** (`CH-02`) dan **Mikrofon Fisik** (`CH-01`) secara bersamaan pada thread terpisah menggunakan `wasapi`, lengkap dengan meteran RMS independen per kanal dan pemilih perangkat audio. |
| **Pemisahan Pembicara Berbasis Kanal** | Mikrofon lokal otomatis diberi label `Speaker 1 (You)` dan audio sistem diberi label `Speaker 2 (Remote)` — mencegah salah identifikasi pembicara. Nama dan warna badge tiap pembicara dapat diubah kapan saja. |
| **Adaptive VAD & Buffer Pre-Roll** | Detektor aktivitas suara berbasis energi RMS (`AdaptiveVADSegmenter`) dengan ring buffer pre-roll `300 ms` agar suku kata awal tidak terpotong, serta batas jeda (`1.5 dtk`), durasi minimum (`5.0 dtk`), maksimum (`25.0 dtk`), dan ambang energi (`300.0`) yang dapat diatur. |
| **Sinkronisasi Kronologis & WAV** | Melakukan downmix dan resampling ke `16 kHz` 16-bit mono PCM, mengemas WAV di memori memakai `hound`, lalu mengurutkan hasil transkripsi paralel dari Mic dan Sistem secara kronologis lewat `StreamSynchronizer`. |
| **Gemini REST STT (ID / EN / Indoglish)** | Memanggil Google Gemini `v1beta/models/{model}:generateContent` langsung lewat TLS bawaan Windows Schannel (`reqwest` + `base64` inline `audio/wav`). Mendukung `gemini-2.5-flash` (default), `gemini-2.5-flash-lite`, `gemini-2.5-pro`, `gemini-2.0-flash`, dan `gemini-flash-latest` untuk bahasa Indonesia, Inggris, dan campur kode (*Indoglish*) secara verbatim. |
| **Post-Processor AI Konservatif** | Opsi perapian tanda baca, kapitalisasi, dan salah ketik akustik dengan penjaga rasio panjang kata `0.5x–1.5x` untuk menolak halusinasi atau ringkasan yang tidak diminta. |
| **Penggabungan Giliran & Riwayat Sesi** | Menggabungkan ucapan beruntun dari pembicara yang sama melewati jeda singkat ke dalam satu kartu yang bisa diedit langsung. Riwayat tersimpan di `%APPDATA%\Transcripter\sessions_index.json` lengkap dengan pencarian, ubah nama, hapus, salin clipboard (`arboard`), dan ekspor `.md`/`.txt` (`rfd`). |
| **Deteksi Meeting Otomatis (Hibrida)** | Menggabungkan deteksi proses via `sysinfo` (`Zoom.exe`, `ms-teams.exe`, `Teams.exe`, `Discord.exe`, `CiscoCollabHost.exe`) dan pemindaian judul jendela Win32 `EnumWindows` (Google Meet di Chrome/Edge/Brave/Firefox/Opera/Vivaldi, Teams, Zoom, Webex, Discord voice) dengan banner 1-klik **Start Transcribe**, hitung mundur 15 detik, dan tunda 30 menit. |
| **Integrasi Native Windows** | API key disimpan terenkripsi di Windows Credential Manager (DPAPI lewat `CredWriteW` / `CredReadW`) dengan fallback `GEMINI_API_KEY` dan `.env`. Dilengkapi System Tray (`tray-icon`), toggle Startup Apps (`winreg`), AppUserModelID, serta pembuat shortcut Desktop dan Start Menu. |

<a id="id-tutorial"></a>
### Tutorial & Penggunaan

#### 1. Instalasi

- **Opsi A — Binary Standalone Siap Pakai (Disarankan):**
  Jalankan `Transcripter.exe` langsung dari folder proyek atau unduh dari [Releases](../../releases). Tidak membutuhkan Python, `.venv`, maupun runtime Qt.
  ```powershell
  .\Transcripter.exe
  ```

- **Opsi B — Build dari Source Code (Rust 2024):**
  Membutuhkan toolchain [Rust](https://rustup.rs/) (edition 2024) di Windows 10/11 64-bit.
  ```powershell
  git clone https://github.com/Asharuu/Transcripter.git
  cd Transcripter
  cargo test
  cargo build --release
  Copy-Item target\release\Transcripter.exe .\Transcripter.exe
  .\Transcripter.exe
  ```

#### 2. Skenario Dasar (Transkripsi Pertama)

1. Buka `.\Transcripter.exe`.
2. Klik **SETTINGS** di bagian bawah sidebar kiri.
3. Masukkan Gemini API key dari [Google AI Studio](https://aistudio.google.com/), klik **Test Connection** untuk memeriksa koneksi dan kuota model, lalu klik **SAVE SETTINGS**.
   *(Sebagai alternatif, salin [`.env.example`](.env.example) menjadi `.env` lalu isi `GEMINI_API_KEY=...`.)*
4. Centang **CH-02 [System]** (audio sistem), **CH-01 [Mic]**, atau keduanya pada panel perangkat, lalu pilih endpoint audio yang diinginkan.
5. Tulis judul sesi dan klik **▶ START**. Meteran RMS `SYS` dan `MIC` akan bergerak independen, dan kartu transkrip akan muncul setiap segmen ucapan selesai.
6. Klik **⏸ PAUSE** untuk menjeda sementara, **■ END** untuk memproses sisa buffer dan menyimpan sesi ke riwayat, atau **Export .md** / **Export .txt** untuk menyimpan file ke lokasi pilihan.

#### 3. Alur Kerja Auto-Deteksi Meeting & System Tray

1. Di menu **SETTINGS**, aktifkan **Auto-detect active meetings**, **Launch Transcripter automatically at Windows startup**, dan **Minimize to System Tray instead of exiting when closing window**.
2. Klik **Create Desktop Shortcut** atau **Create Start Menu Shortcut** (atau jalankan `.\Transcripter.exe --install-shortcuts`).
3. Saat Anda masuk ke panggilan Google Meet, Microsoft Teams, Zoom, Webex, atau Discord voice, Transcripter menampilkan banner deteksi dengan tombol 1-klik **▶ START TRANSCRIBE**.
4. Klik **Speakers** di toolbar workspace kapan saja untuk mengubah nama `Speaker 1 (You)` / `Speaker 2 (Remote)` beserta warna badge-nya.

#### 4. Hapus Integrasi Windows (Uninstall)

Untuk menghapus entri Registry Startup, metadata AppUserModelID, shortcut Desktop/Start Menu, kredensial di Credential Manager, serta folder `%APPDATA%\Transcripter`:
```powershell
powershell -ExecutionPolicy Bypass -File scripts\uninstall.ps1
```

<a id="id-shortcut"></a>
### Shortcut, Flag CLI & Konfigurasi

| Shortcut / Flag | Cakupan | Aksi |
| :--- | :--- | :--- |
| `Ctrl + B` | Di dalam Aplikasi | Tutup atau buka sidebar riwayat sesi sebelah kiri |
| `Esc` | Di dalam Aplikasi | Tutup modal Settings, Speakers, Rename, atau Delete |
| `--startup` / `--minimized` | CLI | Jalankan langsung tersembunyi di Windows System Tray |
| `--install-shortcuts` | CLI | Daftarkan AppUserModelID dan buat shortcut Desktop + Start Menu lalu keluar |

**Lokasi Data & Konfigurasi (Windows):**
- Konfigurasi JSON: `%APPDATA%\Transcripter\config.json`
- Indeks riwayat sesi: `%APPDATA%\Transcripter\sessions_index.json`
- Transkrip tersimpan otomatis: `%APPDATA%\Transcripter\transcripts\*.md` dan `*.txt`
- API key terenkripsi: Windows Credential Manager target `TranscripterApp` (fallback: variabel `GEMINI_API_KEY` atau file `.env`)

<a id="id-arsitektur"></a>
### Arsitektur & Performa

```mermaid
flowchart TD
    SYS["Audio Sistem (WASAPI Loopback CH-02)"] --> CAP["Thread Tangkap WASAPI Latar Belakang"]
    MIC["Mikrofon Fisik (WASAPI Capture CH-01)"] --> CAP
    CAP --> SYNC["PCM Mono 16kHz + Meteran RMS"]
    SYNC --> VAD["AdaptiveVADSegmenter (Pre-Roll 300ms + Potong Jeda/Maks)"]
    VAD --> WAV["Encoder WAV di Memori (hound) + Base64"]
    WAV --> STT["Gemini REST API (generateContent via reqwest/Schannel)"]
    STT --> POST["Post-Processor Konservatif (Penjaga Rasio 0.5x-1.5x)"]
    POST --> ORDER["StreamSynchronizer (Urutan Kronologis)"]
    ORDER --> TURN["SpeakerTurnManager (Gabung Giliran, Warna, MD/TXT)"]
    TURN --> UI["Dashboard Native eframe / egui + System Tray"]
    DETECT["MeetingDetector (sysinfo + Win32 EnumWindows)"] --> UI
```

**Keputusan desain utama:**
- **Single binary ringkas (`3.94 MB`):** Dimigrasikan dari stack Python + `.venv` + PySide6 sebesar `~883 MB` ke binary Rust 2024 native dengan `opt-level = "z"`, LTO penuh, `codegen-units = 1`, `strip = true`, dan `panic = "abort"`.
- **TLS Windows Schannel bawaan:** Menggunakan `reqwest` dengan `native-tls` tanpa membundel OpenSSL, mengikuti sertifikat root OS sekaligus menjaga ukuran binary tetap kecil.
- **Heartbeat hening WASAPI Loopback:** WASAPI loopback tidak memicu event saat tidak ada suara yang diputar. Thread perekam menunggu maksimal `30 ms` per siklus dan mengirim frame hening sintetis saat timeout agar timer jeda VAD tetap akurat tanpa macet.
- **Struktur modul:** [src/audio/](src/audio/) (WASAPI capture, enumerasi perangkat, synchronizer, VAD, detektor meeting), [src/core/](src/core/) (konfigurasi, kredensial DPAPI Win32, manajer giliran pembicara, penyimpanan sesi, startup registry), [src/stt/](src/stt/) (klien REST Gemini, post-processor konservatif), [src/ui/](src/ui/) (dashboard `eframe`/`egui`, tema phosphor, `tray-icon`).

<a id="id-faq"></a>
### FAQ

- **Apakah Transcripter menyimpan file rekaman audio di disk?**
  Tidak. Buffer PCM dan data WAV hanya diproses di memori sementara saat transkripsi dan langsung dibuang setelah respons API diterima. Hanya teks transkrip (`.md` / `.txt`) dan metadata JSON yang disimpan.
- **Di mana Gemini API key disimpan?**
  Terenkripsi di Windows Credential Manager (`CredWriteW` / DPAPI) di bawah target `TranscripterApp`, tidak pernah ditulis polos ke `config.json`.
- **Mengapa Windows Defender SmartScreen kadang muncul pada file `.exe`?**
  `Transcripter.exe` adalah binary open-source yang dikompilasi lokal tanpa sertifikat code-signing komersial. Anda dapat mengaudit kode dan membangunnya sendiri lewat `cargo build --release`.
- **Sistem operasi apa yang didukung?**
  Windows 10 dan Windows 11 (64-bit), karena menggunakan API native Windows WASAPI loopback, Win32 `EnumWindows`, Credential Manager (DPAPI), dan Registry Startup.

---

<p align="center"><em>“Capture every voice cleanly, process audio in memory, ship a single native binary.”</em></p>

## License

MIT — see [LICENSE](LICENSE).

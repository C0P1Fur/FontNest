<div align="center">

<img src="src-tauri/icons/128x128.png" width="96" height="96" alt="FontNest cat icon">

<h1>FontNest</h1>

<p><strong>English</strong> · <a href="README.zh-CN.md">简体中文</a></p>

<p><strong>Find fonts from screenshots, inspect individual characters, and pick the right typeface.</strong></p>
<p>Local font manager · Screenshot matching · Character previews · Font comparison · Collections</p>

<p>
  <a href="https://github.com/C0P1Fur/FontNest/releases"><img src="https://img.shields.io/github/v/release/C0P1Fur/FontNest?include_prereleases&amp;style=flat-square&amp;label=Preview&amp;color=6654A4" alt="Latest release, including previews"></a>
  <a href="#download-and-install"><img src="https://img.shields.io/badge/Windows-x64-3568AD?style=flat-square" alt="Windows x64"></a>
  <a href="https://v2.tauri.app/"><img src="https://img.shields.io/badge/Tauri-2-24C8DB?style=flat-square&amp;logo=tauri&amp;logoColor=white" alt="Tauri 2"></a>
  <a href="https://react.dev/"><img src="https://img.shields.io/badge/React-19-149ECA?style=flat-square&amp;logo=react&amp;logoColor=white" alt="React 19"></a>
  <a href="#license"><img src="https://img.shields.io/badge/License-MIT%20OR%20Apache--2.0-497264?style=flat-square" alt="MIT or Apache-2.0 license"></a>
</p>

<p>
  <a href="https://github.com/C0P1Fur/FontNest/releases/"><img src="https://img.shields.io/badge/Download_FontNest_Preview-latest-3568AD?style=for-the-badge" alt="Download the FontNest preview"></a>
</p>

<p><a href="https://github.com/C0P1Fur/FontNest/releases">All releases</a> · <a href="#screenshots">Screenshots</a> · <a href="#build-and-run-from-source">Build from source</a></p>

</div>

Found a font you like but don't know its name? FontNest searches your local font library for typefaces that resemble the text in a screenshot.

Inspect letters, numbers, and Chinese characters in the results, compare typefaces using the same sample text, and save your picks to collections.

> This guide focuses on Windows. The preview is still in development. See [platform support and limitations](#platform-support-and-limitations) for details.

## Download and install

**Windows is the supported platform for installing the current preview.**

**[Download FontNest](https://github.com/C0P1Fur/FontNest/releases)**

1. Download either the EXE or MSI installer, then run it and follow the installation wizard.
2. Launch **FontNest** from the Start menu.
3. Wait for the initial scan to finish, then browse your system fonts or add your own font folders.

The installer runs without Node.js, pnpm, Rust, or C++ build tools. If the app reports that WebView2 is missing, install the [Microsoft WebView2 Evergreen Runtime](https://developer.microsoft.com/en-us/microsoft-edge/webview2/).

## Screenshots

<p align="center">
  <img src="assets/screenshots/fontnest-main.png" width="900" alt="Font list and detail preview in the FontNest Windows desktop app">
  <br>
  <em>The Windows desktop app after a local scan. The fonts shown depend on your computer.</em>
</p>

## Features

### Match fonts from screenshots

Use a screenshot of text from a poster, webpage, or design mockup to find similar fonts, including scanned fonts you haven't installed.

1. Open **Font Recognition** from the top bar and choose an image, or drag a screenshot file into the app. You can also copy a screenshot to the clipboard and press `Ctrl+Alt+Q` while FontNest is running.
2. Use an image cropped to a single line of text. Local PaddleOCR attempts to fill in the text. Check the result or enter the text manually, then start recognition.
3. Browse the matches and open their details to confirm your choice.

For a CLI example and an explanation of the two-stage matching process, see the [FontFinderLocal migration and reproduction guide (Simplified Chinese)](FONT_MATCHING_REPRODUCTION.zh-CN.md).

<p align="center">
  <img src="assets/screenshots/fontnest-recognize.png" width="900" alt="FontNest screenshot recognition panel">
  <br>
  <em>Choose a screenshot and confirm its text to start matching local fonts.</em>
</p>

### Preview characters

Open the **Characters** tab in a font's detail panel to inspect glyph shapes, strokes, and proportions in a preset grid.

<p align="center">
  <img src="assets/screenshots/fontnest-preview.png" width="250" alt="FontNest character preview grid">
</p>

- Compare uppercase and lowercase letterforms.
- Inspect numerals and common symbols for use in interfaces, headlines, and body text.
- Examine representative Chinese characters when the font supports them.
- Check the sample text and font metadata alongside individual characters.

The grid shows a preset sample. Its appearance depends on the font's character coverage.

### Compare fonts

Compare **2–6 font families** in one panel, with each family shown on its own row using the same sample text and size.

<p align="center">
  <img src="assets/screenshots/fontnest-comparison.png" width="900" alt="FontNest font comparison panel">
</p>

1. Set the sample text and font size in the main view.
2. Enter multi-select mode and choose 2–6 font families.
3. Click **Compare** to see how the selected families render the sample.

Try the actual headline or body copy you plan to use. The comparison shows one style per family and prefers Regular when available.

### Organize fonts into collections

Group fonts by project, use, or style. For example, create collections for a brand's typography, Chinese display fonts, or monospaced and UI fonts.

<p align="center">
  <img src="assets/screenshots/fontnest-categories.png" width="250" alt="Built-in views and custom collections in the FontNest sidebar">
</p>

1. Create a collection in the sidebar.
2. Add selected fonts to the collection.
3. Open the collection to browse its fonts and narrow the results by search or type.

Built-in views such as **All Fonts** and custom collections each have their own sidebar entry. Adding a font to a collection records its membership and leaves its file and installation status intact.

### Manage your font library

- **Scan and preview** system fonts and custom folders, including fonts you haven't installed.
- **Search and filter** by font information, type, and status.
- **Favorite** fonts you use often.
- **Activate and deactivate** fonts for the current Windows user. FontNest manages the copies it installs.
- **Switch themes** between light and dark.

## Platform support and limitations

The v0.1.0 release also includes builds for macOS on Apple Silicon and Linux x64. Installation, runtime behavior, and feature parity on those platforms are unverified in this guide.

- FontNest scans `.ttf`, `.otf`, `.ttc`, and `.otc`. Web font formats such as WOFF and WOFF2 are currently unsupported.
- System fonts are read-only. Deactivation applies to fonts installed by FontNest.
- Screenshot matching searches the local fonts that FontNest has scanned.
- Local OCR attempts to fill in the screenshot text. Check it or enter it manually before matching fonts.
- Clear, undistorted images of a single line of text work best. Busy backgrounds, blur, perspective, and unusual spacing can affect results.

## Build and run from source

Use these steps to modify, debug, or build FontNest on Windows. Run the project commands in PowerShell from the repository root, where `package.json`, `Cargo.toml`, and `src-tauri` are located.

The first dependency installation and build require internet access. The initial Rust build may take a while.

### 1. Set up the development environment

- **Git** to clone the repository. You can also download a source ZIP from GitHub.
- **Node.js 24.x**, including npm, to satisfy the Vite and Vitest versions in the lockfile.
- **pnpm 11.x** for the project's dependency build-script configuration.
- **Stable Rust with the MSVC toolchain** to compile the desktop app. The project has no verified minimum Rust version.
- **Microsoft C++ Build Tools** with the **Desktop development with C++** workload.
- **Microsoft Edge WebView2 Runtime** to render the desktop UI.

#### Install Git and Node.js

Download the Windows installers from the [Git website](https://git-scm.com/downloads/win) and the [Node.js website](https://nodejs.org/en/download). Select Node.js **24.x**. Reopen PowerShell after installing and check the versions.

```powershell
git --version
node --version
npm --version
```

Each command should report a version. Node.js should report `v24.x.x`.

#### Install pnpm

Use npm to install the project's pnpm major version. See the [pnpm installation guide](https://pnpm.io/installation) for more details.

```powershell
npm install --global pnpm@11
pnpm --version
```

The version should start with `11.`.

#### Install the C++ build tools

Download and open the [Visual Studio Build Tools installer](https://visualstudio.microsoft.com/visual-cpp-build-tools/).

1. Select **Desktop development with C++**.
2. Keep the MSVC compiler tools and Windows SDK selected.
3. Complete the installation and restart if prompted.

If you already have Visual Studio, check for the workload in Visual Studio Installer.

#### Install Rust

Download and run `rustup-init.exe` from the [Rust website](https://www.rust-lang.org/tools/install). Use the MSVC toolchain for your machine's architecture. Reopen PowerShell and run the following commands.

```powershell
rustup default stable-msvc
rustc --version
cargo --version
rustup show active-toolchain
```

The active toolchain name should include `windows-msvc`.

#### Check WebView2

If Microsoft Edge WebView2 Runtime is missing, install the Evergreen Runtime from the [Microsoft WebView2 download page](https://developer.microsoft.com/en-us/microsoft-edge/webview2/).

For details on the C++ tools, MSVC toolchain, and WebView2, see [Tauri's Windows prerequisites](https://v2.tauri.app/start/prerequisites/#windows).

### 2. Get the source

Open PowerShell where you want to store the project, then clone the repository and enter its directory.

```powershell
git clone https://github.com/C0P1Fur/FontNest.git FontNest
cd FontNest
```

You can also select **Code → Download ZIP** on GitHub, extract it, and open PowerShell in the folder containing `package.json`.

Check that PowerShell lists all three entries.

```powershell
Get-Item package.json, Cargo.toml, src-tauri
```

### 3. Install project dependencies

```powershell
pnpm install --frozen-lockfile
```

This installs the frontend dependencies and the Tauri CLI. The desktop build downloads the Rust dependencies.

### 4. Run the desktop app in development mode

```powershell
pnpm desktop
```

This starts the frontend dev server, compiles the Rust backend, and opens the **FontNest** desktop window. On the first launch, FontNest scans your local fonts and shows the results in its font list.

Keep the terminal open during development. Press `Ctrl+C` to stop the debug session.

### 5. Compile a release build

To build a standalone executable, use `--no-bundle` to skip the installer packaging step. See the [Tauri CLI reference](https://v2.tauri.app/reference/cli/#build).

```powershell
pnpm tauri build --no-bundle
```

With the default build directory and target, the executable is at `target/release/fontnest.exe`. Run it from the project root.

```powershell
.\target\release\fontnest.exe
```

The executable requires WebView2 Runtime and runs independently of the Vite dev server. If you set `CARGO_TARGET_DIR` or build for a different target, check the build log for the output path.

### 6. Build an installer (optional)

To package an NSIS installer with your local changes, run:

```powershell
pnpm tauri build --bundles nsis
```

The default output directory is `target/release/bundle/nsis/`. Open it and run the generated installer.

```powershell
Invoke-Item .\target\release\bundle\nsis
```

The NSIS installer is configured for per-user installation and offers Simplified Chinese and English.

To build all bundles specified by the current `targets: "all"` configuration, run:

```powershell
pnpm desktop:build
```

MSI packaging on Windows may require additional system components. Check the build log for the generated filenames.

### Preview the frontend in a browser

After installing the frontend dependencies, start Vite and open [localhost on port 1420](http://localhost:1420).

```powershell
pnpm dev
```

Browser mode uses mock data. Use the desktop app to browse your local font library, install or remove fonts, and match screenshots.

## Troubleshooting

### PowerShell can't find node, pnpm, or cargo

Reopen PowerShell so it picks up changes to PATH, then rerun the version checks. If a command is still missing, check that its installer added it to PATH.

If PowerShell blocks `npm.ps1` or `pnpm.ps1`, use the corresponding `.cmd` entry points.

```powershell
npm.cmd install --global pnpm@11
pnpm.cmd install --frozen-lockfile
pnpm.cmd desktop
```

### The build can't find link.exe or the Windows SDK

In Visual Studio Installer, verify that **Desktop development with C++**, the MSVC tools, and the Windows SDK are installed. Check that the active Rust toolchain includes `windows-msvc`.

```powershell
rustup show active-toolchain
```

After fixing the setup, reopen PowerShell and rebuild.

### Dependency installation reports an unsupported Node.js version

Use Node.js 24.x. The testing tools in the lockfile require a newer Node.js version than Vite alone.

### pnpm skipped the esbuild build script

Confirm you're using pnpm 11.x and that `pnpm-workspace.yaml` contains the following setting.

```yaml
allowBuilds:
  esbuild: true
```

Run dependency installation again. If needed, rebuild esbuild.

```powershell
pnpm rebuild esbuild
```

### Port 1420 is already in use

The dev server uses port `1420`. If `pnpm dev` is already running, stop it with `Ctrl+C` before running `pnpm desktop`, which starts its own frontend dev server.

### MSI packaging reports "failed to run light.exe"

MSI packaging may require the Windows **VBSCRIPT** optional feature. See [Tauri's MSI installer prerequisites](https://v2.tauri.app/start/prerequisites/#vbscript-for-msi-installers).

You can also build the standalone executable or an NSIS installer.

```powershell
# Build the executable only
pnpm tauri build --no-bundle

# Build the NSIS installer only
pnpm tauri build --bundles nsis
```

### Why don't my added fonts show up?

- Open the desktop app to access your local library.
- Make sure you've added the font folder and refreshed the index.
- Verify that the files are in a supported format.
- Clear any search terms, collection selections, or status filters that might hide the fonts.
- Make sure the fonts still exist and your Windows user can read them.

If a font lacks a character in the sample text, the preview may render that character with a fallback font.

### Why don't activated fonts show up in other apps?

Confirm that FontNest reports a successful installation. Some apps cache their font lists. Reopen the font picker or restart the app.

### Why are the screenshot matches inaccurate?

Use a clear, undistorted crop of a single line against a clean background and verify the text. FontNest can match only the fonts it has scanned. If the original is missing from your library, results may include similar local fonts.

## Development

FontNest uses React, TypeScript, Vite, Zustand, and Tauri 2. The core font logic is written in Rust.

```text
src/                    React UI, state management, and IPC wrappers
src-tauri/              Tauri desktop shell, commands, shortcuts, and font protocol
crates/fontnest-core/   Font scanning, parsing, installation, collections, and matching
crates/fontnest-cli/    Command-line entry point for debugging core features
assets/screenshots/    Desktop screenshots used in the READMEs
```

The Rust core can be exercised independently through the CLI or tests. Run the following commands from the repository root.

```powershell
# Check TypeScript types
pnpm typecheck

# Run frontend tests
pnpm test

# Build the frontend for production
pnpm build

# Test the Rust core
cargo test -p fontnest-core

# Check the entire Rust workspace
cargo check --workspace
```

## License

FontNest is dual-licensed under **MIT OR Apache-2.0**. You may choose either license.

- [MIT License](LICENSE-MIT)
- [Apache License 2.0](LICENSE-APACHE)

Fonts you import are governed by their own licenses. Check the applicable terms before using or distributing them.

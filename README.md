[한국어](README.ko.md) | **English** | [日本語](README.ja.md) | [简体中文](README.zh-CN.md)

# ZipMania

![Platform](https://img.shields.io/badge/platform-Windows%20%7C%20macOS-blue)
![Formats](https://img.shields.io/badge/read-50%2B_formats-green)
![License](https://img.shields.io/badge/license-Apache_2.0-lightgrey)

An archive manager for Windows and macOS that opens 50+ archive formats and creates **7Z · ZIP · TAR**.
Fast ZIP processing, built-in preview, and Explorer right-click integration.

**Download:** [https://kilho.net/zipmania](https://kilho.net/zipmania)

## Features

* Open **50+ formats** including ZIP, RAR, 7Z, EGG, ALZ and ISO
* Create **7Z · ZIP · TAR** archives
* Preview images and text without extracting
* Extract only the files you select
* Open an archive nested inside another archive
* Password protection (including 7Z file name encryption) and split archives
* Fix garbled file names in old ZIP files made in other languages (automatic detection or manual choice)
* Command-line compression and extraction (window or console; Total Commander and other external callers; Windows)
* Verify the archive and delete the sources after compression
* Add/remove entries and run integrity checks
* Run jobs at low priority (Windows)
* Choose whether double-clicking an archive opens it or extracts it right away
* Windows security scanning (AMSI)
* Explorer right-click menu (flat or cascading) and file associations; Finder services on macOS
* 8 themes, including light and dark
* **23 languages**

## Fast ZIP Processing

A dedicated ZIP engine handles ZIP archives directly. All other formats are also handled by our own engines, so no 7z.dll is needed.

| Operation                   | vs. 7-Zip (7z.dll) |
| --------------------------- | -----------: |
| Large-file compression      | **up to 7.6×** |
| Many small files            | **up to 6.5×** |
| Extraction                  | **up to 2.2×** |

## Supported Formats

**Read:** 7Z, ZIP, ZIPX, JAR, RAR, EGG, ALZ, TAR, GZ, BZ2, XZ, ZST, ISO, IMG, WIM, DMG, MSI, RPM, DEB, CBZ, CBR and more (50+ in total)

**Write:** `7z` · `zip` · `tar`

## Command Line (Windows)

Compress, extract, list and test from the command line. Both Bandizip and 7-Zip option spellings are accepted, and there are two executables — the same split as Bandizip's `Bandizip.exe`/`bc.exe` and 7-Zip's `7zG.exe`/`7z.exe`.

* **`ZipMania.exe <command> …`** — shows the progress in a **window**. Use it from places without a console (Total Commander, shortcuts). Compression and extraction get a progress window; list and test open the archive in the main window.
* **`zm.exe <command> …`** — prints to the **console**. cmd and scripts wait for it and receive the exit code (0/1/2). Giving `zm` anything but a command is an error.

`ZipMania.exe <file>` opens that file in the window.

Add `--lang <code>` (e.g. `ZipMania.exe --lang en`) to run in that language this time only; the language in Settings is not changed.

### Usage

```
<exe> a|c [options] <archive> <input...>    add / create
<exe> x|e [options] <archive> [entry...]    extract (x keeps paths, e flattens)
<exe> bx  [options] <archive...>            extract each archive into a folder named after it
<exe> l   [options] <archive>               list
<exe> t   [options] <archive>               test
```

`<exe>` is `ZipMania.exe` (progress window) or `zm` (console); the parameters are the same for both. Options take both `-name:value` (Bandizip) and `-namevalue` (7-Zip). Items after the archive are the inputs when creating, or the entries to extract (none = all). `zm` alone prints the help.

### Examples

```
ZipMania.exe c -l:9 -fmt:7z -testdst -delsrc -date "backup_%y%m%d_%H%M.7z" "D:\Work"        # progress window, verify then delete sources
zm c -l:9 -fmt:7z -v:4GB -aou -testdst -delsrc -date "backup_%y%m%d_%H%M.7z" "D:\Work"   # the same in the console, split 7z
zm a -mx9 -psecret backup.7z D:\Work                                              # 7-Zip spelling, add to an existing archive
zm x -o:D:\Out -target:auto backup.7z                                             # extract into a folder named after the archive
zm e -y backup.zip docs\readme.txt                                                  # one entry, no paths, overwrite
zm bx a.zip b.7z                                                                       # extract into a\ and b\ respectively
zm l backup.7z.001                                                                     # list the first volume of a split set
```

| Verb | Meaning |
| --- | --- |
| `a` / `c` | Compress (`a` adds to an existing archive) |
| `x` / `e` | Extract (`e` flattens the folder structure) |
| `bx` | Extract several archives, each into a folder named after it (Bandizip `bx`; `-target:name` by default) |
| `l` / `t` | List / integrity test |

| Option | Meaning |
| --- | --- |
| `-l:0..9` `-mx9` | Compression level |
| `-fmt:zip\|7z\|tar` `-t7z` | Format (defaults to the archive extension) |
| `-v:700M` `-v700m` | Volume size for split archives (K/M/G) |
| `-p:password` `-ppassword` | Password |
| `-t:N` `-mmt=N` | Thread count (7z) |
| `-o:dir` `-odir` | Extraction folder (default: current folder) |
| `-target:auto\|name\|none` | Extract into a subfolder named after the archive (`auto` = only when there is more than one top-level item) |
| `-aoa` `-y` / `-aos` / `-aou` | If the target exists: overwrite / skip / rename to `name (2)` (create defaults to overwrite, extract to skip) |
| `-testdst` | Verify the archive after creation |
| `-delsrc` `-sdel` | Delete the sources when verification passes |
| `-date` | Replace `%Y %y %m %d %H %M %S` in the file name with the current time |
| `-r` `-bd` `-bb*` `-bs*` `-cp:*` | Ignored (7-Zip / Bandizip compatibility) |

When `ZipMania.exe` shows a window, `-t:<n>` (threads) is ignored and the window asks about overwriting (`-aoa`/`-aos`/`-aou`) and passwords on extraction. Adding to an existing archive (`a`) is `zm` only.

Exit code is 0 (success) / 1 (warning: missing items, failed check, skipped) / 2 (error). Inside a `.bat` file write `%` as `%%` (the cmd prompt, PowerShell and Total Commander pass it through as is).

Total Commander user command example — command `ZipMania.exe` (progress window) or `zm.exe` (console window), parameters `c -l:9 -fmt:7z -aou -testdst -delsrc -date "%T%S %y%m%d_%H%M".7z "%P%S"` (packs the selection into a dated 7z in the target panel folder).

## Requirements

* Windows 10 or later
* macOS 12 or later (Intel and Apple Silicon)

## Building from Source

The UI libraries used by the source are published as [KilhoUI-Pub](https://github.com/newkilho/KilhoUI-Pub). In the `Cargo.toml` files, replace the local paths of `kilhoui` and every `klib-*` like this:

```toml
kilhoui = { package = "kilhoui-pub", git = "https://github.com/newkilho/KilhoUI-Pub", tag = "v0.1.1", features = ["static"] }
klib-dialog = { git = "https://github.com/newkilho/KilhoUI-Pub", tag = "v0.1.1" }   # same for the other klib-*
```

Replace the compression engine with [KPack-Pub](https://github.com/newkilho/KPack-Pub) (Windows). It uses the `7z.dll` of an installed 7-Zip instead of the built-in engine, so 7-Zip is required and the speeds in the table above do not apply.

```toml
kpack-format = { git = "https://github.com/newkilho/KPack-Pub", tag = "v0.1.0" }
kpack-rar = { git = "https://github.com/newkilho/KPack-Pub", tag = "v0.1.0" }
```

## Author

**Kilho.net** · [https://kilho.net/zipmania](https://kilho.net/zipmania)

My very first vibe-coded project. Thoughts and suggestions are always welcome.

## License

The program itself is **freeware** - free for anyone, at home, at work, at
school or in government, with no ads and no bundled installers.

The source code is licensed under the **Apache License 2.0** (see `LICENSE`).
The reusable crates under `crates/` are dual licensed as **MIT OR Apache-2.0**.
The "ZipMania" name, logos and icons are trademarks of Kilho.net and are not
covered by that license - distribute modified versions under a different name.

Open-source components used by ZipMania (LZMA SDK and others) are listed in
`THIRD-PARTY-NOTICES.txt`.

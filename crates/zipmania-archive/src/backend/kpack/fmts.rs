//! 그 밖 형식 어댑터 — rar, cab, wim, msi(cfb), chm, cpio, ar/deb, rpm, xar/pkg, lzh, arj, nsis (D3.33)
//! 원본 하나 → SzSink 형식은 Gen 하나, rar 는 볼륨 경로를 스스로 찾는 Rar

use std::cell::RefCell;
use std::io::{BufReader, Seek};
use std::path::Path;

use kpack_format::{Error as KError, Kind, Limits, ParOptions, SzSink};
use kpack_rar::{Rar, RarSink};

use crate::names::NameEnc;

use super::arch::{clean, open_src, unix_ft, Arch, Ent, Src, PAR_MEMORY};

/// 옛 이름 원본들 → 인코딩, 사용자 선택 우선 (D3.25)
fn legacy_enc<'a>(legacy: Vec<&'a [u8]>, archive: &str) -> Option<NameEnc> {
    if legacy.is_empty() {
        None
    } else {
        crate::names::override_for(archive).or_else(|| crate::names::detect(legacy))
    }
}

/// DOS 로컬 시각 → FILETIME
fn dos_ft(d: u32) -> Option<u64> {
    let t = crate::stamp::from_dos((d >> 16) as u16, d as u16)?;
    let d = t.duration_since(std::time::UNIX_EPOCH).ok()?;
    Some((d.as_secs() + 11_644_473_600) * 10_000_000 + u64::from(d.subsec_nanos() / 100))
}

/// 0 = 시각 없음
fn ft(v: u64) -> Option<u64> {
    (v != 0).then_some(v)
}

fn file(path: String, size: u64) -> Ent {
    Ent { path, size, size_known: true, ..Ent::default() }
}

// ─────────────────────────── 원본 하나 형식 ───────────────────────────

/// 원본 하나에서 SzSink 로 푸는 형식
pub(super) trait Fx: Send {
    fn run(&self, r: &mut BufReader<Src>, sink: &mut dyn SzSink) -> Result<(), KError>;
}

macro_rules! fx {
    ($($t:ty),*) => {$(
        impl Fx for $t {
            fn run(&self, r: &mut BufReader<Src>, sink: &mut dyn SzSink) -> Result<(), KError> {
                self.extract(r, sink)
            }
        }
    )*};
}

fx!(kpack_format::Cfb, kpack_format::Chm, kpack_format::Cpio, kpack_format::Ar, kpack_format::Rpm, kpack_format::Xar, kpack_format::Lzh, kpack_format::Arj, kpack_format::Nsis);

impl Fx for kpack_format::Cab {
    fn run(&self, r: &mut BufReader<Src>, sink: &mut dyn SzSink) -> Result<(), KError> {
        self.extract(std::slice::from_mut(r), &kpack_format::CabOptions { limits: Limits::default() }, sink)
    }
}

impl Fx for kpack_format::Wim {
    fn run(&self, r: &mut BufReader<Src>, sink: &mut dyn SzSink) -> Result<(), KError> {
        let opt = kpack_format::WimOptions { limits: Limits::default(), par: ParOptions { max_memory: PAR_MEMORY, ..ParOptions::default() } };
        self.extract(std::slice::from_mut(r), &opt, sink)
    }
}

/// 열린 형식 + 목록
struct Gen<F: Fx> {
    f: F,
    ents: Vec<Ent>,
    enc: Option<NameEnc>,
}

impl<F: Fx> Arch for Gen<F> {
    fn entries(&self) -> &[Ent] {
        &self.ents
    }

    fn name_encoding(&self) -> Option<NameEnc> {
        self.enc
    }

    fn extract(&self, archive: &str, _password: Option<&str>, sink: &mut dyn SzSink) -> Result<(), KError> {
        let mut r = BufReader::with_capacity(1 << 16, open_src(archive)?);
        self.f.run(&mut r, sink)
    }
}

fn gen<F: Fx + 'static>(f: F, ents: Vec<Ent>, enc: Option<NameEnc>) -> Box<dyn Arch> {
    Box::new(Gen { f, ents, enc })
}

/// 원본 하나 형식 열기, k = 직접 여는 형식이어야 함
pub(super) fn open_one(k: Kind, src: &mut Src, archive: &str) -> Result<Box<dyn Arch>, KError> {
    let mut r = BufReader::with_capacity(1 << 16, &mut *src);
    Ok(match k {
        Kind::Cab => {
            let c = kpack_format::Cab::open(&mut r)?;
            let legacy = c.entries().iter().filter(|e| e.attrib & 0x80 == 0 && !e.raw_name.is_ascii()).map(|e| e.raw_name.as_slice()).collect();
            let enc = legacy_enc(legacy, archive);
            let ents = c
                .entries()
                .iter()
                .map(|e| {
                    let name = match enc {
                        Some(x) if e.attrib & 0x80 == 0 => x.decode(&e.raw_name),
                        _ => e.name_lossy(),
                    };
                    Ent { mtime: dos_ft(e.dos_time), ..file(clean(&name), e.size) }
                })
                .collect();
            gen(c, ents, enc)
        }
        Kind::Wim => {
            let w = kpack_format::Wim::open(&mut r, Limits::default())?;
            let ents = w.entries().iter().map(|e| Ent { is_dir: e.is_dir, mtime: ft(e.mtime), ..file(clean(&e.name), e.size) }).collect();
            gen(w, ents, None)
        }
        Kind::Compound => {
            let c = kpack_format::Cfb::open(&mut r)?;
            let ents = c.entries().iter().map(|e| Ent { is_dir: e.is_dir, mtime: ft(e.mtime), ..file(clean(&e.name), e.size) }).collect();
            gen(c, ents, None)
        }
        Kind::Chm => {
            let c = kpack_format::Chm::open(&mut r)?;
            let ents = c.entries().iter().map(|e| Ent { is_dir: e.is_dir, ..file(clean(&e.name), e.size) }).collect();
            gen(c, ents, None)
        }
        Kind::Cpio => {
            let c = kpack_format::Cpio::open(&mut r)?;
            let legacy = c.entries().iter().filter(|e| std::str::from_utf8(&e.path).is_err()).map(|e| e.path.as_slice()).collect();
            let enc = legacy_enc(legacy, archive);
            let ents = c
                .entries()
                .iter()
                .map(|e| {
                    let name = match enc {
                        Some(x) if std::str::from_utf8(&e.path).is_err() => x.decode(&e.path),
                        _ => e.name.clone(),
                    };
                    Ent { is_dir: e.is_dir, mtime: e.mtime.and_then(|t| unix_ft(i64::from(t))), ..file(clean(&name), e.size) }
                })
                .collect();
            gen(c, ents, enc)
        }
        Kind::Ar => {
            let a = kpack_format::Ar::open(&mut r)?;
            let legacy = a.entries().iter().filter(|e| std::str::from_utf8(&e.path).is_err()).map(|e| e.path.as_slice()).collect();
            let enc = legacy_enc(legacy, archive);
            let ents = a
                .entries()
                .iter()
                .map(|e| {
                    let name = match enc {
                        Some(x) if std::str::from_utf8(&e.path).is_err() => x.decode(&e.path),
                        _ => e.name.clone(),
                    };
                    Ent { mtime: e.mtime.and_then(|t| unix_ft(i64::from(t))), ..file(clean(&name), e.size) }
                })
                .collect();
            gen(a, ents, enc)
        }
        Kind::Rpm => {
            let p = kpack_format::Rpm::open(&mut r)?;
            let ents = p
                .entries()
                .iter()
                .map(|e| Ent { size_known: false, mtime: e.mtime.and_then(|t| unix_ft(i64::from(t))), ..file(clean(&e.name), e.size) })
                .collect();
            gen(p, ents, None)
        }
        Kind::Xar => {
            let x = kpack_format::Xar::open(&mut r)?;
            let ents = x.entries().iter().map(|e| Ent { is_dir: e.is_dir, mtime: e.mtime, ..file(clean(&e.name), e.size) }).collect();
            gen(x, ents, None)
        }
        Kind::Lzh => {
            let l = kpack_format::Lzh::open(&mut r)?;
            let legacy = l.entries().iter().filter(|e| !e.raw_name.is_ascii()).map(|e| e.raw_name.as_slice()).collect();
            let enc = legacy_enc(legacy, archive);
            let ents = l
                .entries()
                .iter()
                .map(|e| {
                    let name = match enc {
                        Some(x) => x.decode(&e.raw_name),
                        None => e.name.clone(),
                    };
                    let mtime = e.unix_time.and_then(|t| unix_ft(i64::from(t))).or_else(|| dos_ft(e.dos_time));
                    Ent { is_dir: e.is_dir, packed: e.pack_size, crc: Some(u32::from(e.crc)), mtime, ..file(clean(&name), e.size) }
                })
                .collect();
            gen(l, ents, enc)
        }
        Kind::Arj => {
            let a = kpack_format::Arj::open(&mut r)?;
            let legacy = a.entries().iter().filter(|e| !e.raw_name.is_ascii()).map(|e| e.raw_name.as_slice()).collect();
            let enc = legacy_enc(legacy, archive);
            let ents = a
                .entries()
                .iter()
                .map(|e| {
                    let name = match enc {
                        Some(x) => x.decode(&e.raw_name),
                        None => e.name.clone(),
                    };
                    Ent { is_dir: e.is_dir, packed: e.pack_size, crc: Some(e.crc), mtime: dos_ft(e.dos_time), ..file(clean(&name), e.size) }
                })
                .collect();
            gen(a, ents, enc)
        }
        Kind::Nsis => {
            let seen = RefCell::new(Vec::<Vec<u8>>::new());
            let first = |b: &[u8]| {
                if !b.is_ascii() {
                    seen.borrow_mut().push(b.to_vec());
                }
                crate::names::fallback().decode(b)
            };
            let mut n = kpack_format::Nsis::open_with(&mut r, &first)?;
            let seen = seen.into_inner();
            let enc = legacy_enc(seen.iter().map(Vec::as_slice).collect(), archive);
            if let Some(x) = enc.filter(|&x| x != crate::names::fallback()) {
                r.seek(std::io::SeekFrom::Start(0))?;
                n = kpack_format::Nsis::open_with(&mut r, &|b: &[u8]| x.decode(b))?;
            }
            let ents = n
                .entries()
                .iter()
                .map(|e| Ent {
                    path: clean(&e.name),
                    size: e.size.unwrap_or(0),
                    size_known: e.size.is_some(),
                    packed: e.pack_size.unwrap_or(0),
                    mtime: e.mtime,
                    ..Ent::default()
                })
                .collect();
            gen(n, ents, enc)
        }
        _ => return Err(KError::Unsupported("kind")),
    })
}

// ─────────────────────────── rar ───────────────────────────

/// rar 확장자 또는 서명
pub(super) fn is_rar(ext: &str, head: &[u8]) -> bool {
    matches!(ext, "rar" | "r00" | "cbr") || head.starts_with(b"Rar!\x1a\x07")
}

struct RarArch {
    rar: Rar,
    ents: Vec<Ent>,
    enc: Option<NameEnc>,
}

/// SzSink → RarSink 다리
struct Bridge<'s>(&'s mut dyn SzSink);

impl RarSink for Bridge<'_> {
    fn wanted(&mut self, index: usize) -> bool {
        self.0.wanted(index)
    }
    fn start(&mut self, index: usize) -> std::io::Result<()> {
        self.0.start(index)
    }
    fn data(&mut self, buf: &[u8]) -> std::io::Result<()> {
        self.0.data(buf)
    }
    fn finish(&mut self, index: usize, result: Result<(), KError>) -> std::io::Result<()> {
        self.0.finish(index, result)
    }
}

/// rar 열기, 볼륨 = Rar 가 같은 폴더에서 찾음, 분할(.001) 원본은 Err
pub(super) fn open_rar(archive: &str, password: Option<&str>) -> Result<Box<dyn Arch>, KError> {
    if crate::volumes::split_base(Path::new(archive)).is_some() {
        return Err(KError::Unsupported("split rar"));
    }
    let rar = Rar::open(Path::new(archive), password, Limits::default())?;
    let legacy = rar.entries().iter().filter_map(|e| e.raw_name.as_deref()).collect();
    let enc = legacy_enc(legacy, archive);
    let ents = rar
        .entries()
        .iter()
        .map(|e| {
            let name = match (enc, &e.raw_name) {
                (Some(x), Some(raw)) => x.decode(raw),
                _ => e.name.clone(),
            };
            Ent {
                path: clean(&name),
                is_dir: e.dir,
                size: e.size,
                size_known: !e.dir && e.link.is_none(),
                packed: e.packed,
                mtime: e.mtime.or_else(|| e.dos_time.and_then(dos_ft).map(|f| f + u64::from(e.dos_sub))),
                crc: e.crc,
            }
        })
        .collect();
    Ok(Box::new(RarArch { rar, ents, enc }))
}

impl Arch for RarArch {
    fn entries(&self) -> &[Ent] {
        &self.ents
    }

    fn name_encoding(&self) -> Option<NameEnc> {
        self.enc
    }

    fn extract(&self, _archive: &str, _password: Option<&str>, sink: &mut dyn SzSink) -> Result<(), KError> {
        self.rar.extract(&mut Bridge(sink))
    }
}

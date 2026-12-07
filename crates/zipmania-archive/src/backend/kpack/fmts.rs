//! 그 밖 형식 어댑터 — zip (분할 .z01, .zip.001, 손상 복구), rar, cab, wim, msi(cfb), chm, cpio, ar/deb, rpm, xar/pkg, lzh, arj, nsis (D3.34), 디스크 이미지 iso/udf/img/dmg/squashfs (D3.35)
//! 원본 하나 → SzSink 형식은 Gen 하나, rar 는 볼륨 경로를 스스로 찾는 Rar

use std::cell::RefCell;
use std::io::{BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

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
fx!(kpack_format::Udf, kpack_format::Iso, kpack_format::Fat, kpack_format::Partitions, kpack_format::Ntfs, kpack_format::Dmg, kpack_format::Squashfs);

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
            let (n, enc) = legacy_open(&mut r, archive, |r, oem| kpack_format::Nsis::open_with(r, oem))?;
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
        Kind::DiskImage => {
            drop(r);
            return open_image(src, archive);
        }
        _ => return Err(KError::Unsupported("kind")),
    })
}

/// 이름 바이트 → 글자 함수를 받는 open_with 형식, 기본값으로 한 번 열어 비ASCII 이름을 모으고 판별이 다르면 다시 엶 (D3.25)
fn legacy_open<T, R: Read + Seek>(r: &mut R, archive: &str, open: impl Fn(&mut R, &dyn Fn(&[u8]) -> String) -> Result<T, KError>) -> Result<(T, Option<NameEnc>), KError> {
    let fb = crate::names::fallback();
    let seen = RefCell::new(Vec::<Vec<u8>>::new());
    let first = |b: &[u8]| {
        if !b.is_ascii() {
            seen.borrow_mut().push(b.to_vec());
        }
        fb.decode(b)
    };
    let t = open(r, &first)?;
    let seen = seen.take();
    let enc = legacy_enc(seen.iter().map(Vec::as_slice).collect(), archive);
    match enc {
        Some(x) if x != fb => {
            r.seek(SeekFrom::Start(0))?;
            Ok((open(r, &|b: &[u8]| x.decode(b))?, enc))
        }
        _ => Ok((t, enc)),
    }
}

// ─────────────────────────── 디스크 이미지 ───────────────────────────

/// 시도 결과 → 끝(Some) 또는 다음 시도(None, 마지막 오류 기록)
fn attempt(r: Result<Box<dyn Arch>, KError>, last: &mut KError) -> Option<Result<Box<dyn Arch>, KError>> {
    match r {
        Ok(a) => Some(Ok(a)),
        Err(KError::Io(e)) => Some(Err(KError::Io(e))),
        Err(e) => {
            *last = e;
            None
        }
    }
}

/// iso, udf, img, 7-Zip 차례 UDF → ISO → FAT → NTFS → GPT → MBR (D3.35)
fn open_image(src: &mut Src, archive: &str) -> Result<Box<dyn Arch>, KError> {
    let mut r = BufReader::with_capacity(1 << 16, &mut *src);
    let mut last = KError::Data("not a disk image");
    type Try<'a> = fn(&mut BufReader<&'a mut Src>, &str) -> Result<Box<dyn Arch>, KError>;
    let tries: [Try; 6] = [
        |r, _| {
            let u = kpack_format::Udf::open(r)?;
            let ents = u.entries().iter().map(|e| Ent { is_dir: e.is_dir, mtime: e.mtime, ..file(clean(&e.name), e.size) }).collect();
            Ok(gen(u, ents, None))
        },
        |r, archive| {
            let (i, enc) = legacy_open(r, archive, |r, oem| kpack_format::Iso::open_with(r, oem))?;
            let ents = i
                .entries()
                .iter()
                .map(|e| Ent { is_dir: e.is_dir, size_known: e.symlink.is_none(), mtime: e.mtime, ..file(clean(&e.name), e.size) })
                .collect();
            Ok(gen(i, ents, enc))
        },
        |r, archive| {
            let (f, enc) = legacy_open(r, archive, |r, oem| kpack_format::Fat::open_with(r, oem))?;
            let ents = f.entries().iter().map(|e| Ent { is_dir: e.is_dir, mtime: dos_ft(e.dos_time), ..file(clean(&e.name), e.size) }).collect();
            Ok(gen(f, ents, enc))
        },
        |r, _| {
            let n = kpack_format::Ntfs::open(r)?;
            let ents = n
                .entries()
                .iter()
                .map(|e| Ent {
                    is_dir: e.is_dir,
                    size_known: !e.is_dir && e.reparse.is_none(),
                    packed: e.pack_size.unwrap_or(0),
                    mtime: e.mtime,
                    ..file(clean(&e.name), e.size)
                })
                .collect();
            Ok(gen(n, ents, None))
        },
        |r, _| parts(kpack_format::Partitions::open_gpt(r)?),
        |r, _| parts(kpack_format::Partitions::open_mbr(r)?),
    ];
    for f in tries {
        r.seek(SeekFrom::Start(0))?;
        if let Some(x) = attempt(f(&mut r, archive), &mut last) {
            return x;
        }
    }
    Err(last)
}

fn parts(p: kpack_format::Partitions) -> Result<Box<dyn Arch>, KError> {
    let ents = p.entries().iter().map(|e| file(clean(&e.name), e.size)).collect();
    Ok(gen(p, ents, None))
}

/// Kind 밖 확장자 형식(dmg, squashfs), 해당 없음 = None
pub(super) fn open_by_ext(ext: &str, src: &mut Src, archive: &str) -> Option<Result<Box<dyn Arch>, KError>> {
    if !matches!(ext, "dmg" | "squashfs") {
        return None;
    }
    let mut r = BufReader::with_capacity(1 << 16, &mut *src);
    Some((|| -> Result<Box<dyn Arch>, KError> {
        match ext {
            "dmg" => {
                let d = kpack_format::Dmg::open(&mut r)?;
                let ents = d
                    .entries()
                    .iter()
                    .map(|e| Ent { size_known: false, packed: e.pack_size, ..file(clean(&e.name), e.size) })
                    .collect();
                Ok(gen(d, ents, None))
            }
            _ => {
                let (q, enc) = legacy_open(&mut r, archive, |r, oem| kpack_format::Squashfs::open_with(r, oem))?;
                let ents = q
                    .entries()
                    .iter()
                    .map(|e| Ent {
                        is_dir: e.is_dir,
                        size_known: e.symlink.is_none(),
                        packed: e.pack_size.unwrap_or(0),
                        mtime: e.mtime.and_then(|t| unix_ft(i64::from(t))),
                        ..file(clean(&e.name), e.size)
                    })
                    .collect();
                Ok(gen(q, ents, enc))
            }
        }
    })())
}

// ─────────────────────────── zip ───────────────────────────

struct ZipArch {
    zip: kpack_format::Zip,
    ents: Vec<Ent>,
    enc: Option<NameEnc>,
}

/// 분할 zip 조각들(x.z01 … x.zip), 하나뿐 = None
fn zip_parts(archive: &str) -> Option<Vec<std::path::PathBuf>> {
    Some(kpack_format::spanned_parts(Path::new(archive))).filter(|v| v.len() > 1)
}

/// zip 원본, 분할 = 조각 이어 읽기, 그 밖 = open_src
fn zip_src(archive: &str) -> std::io::Result<Src> {
    match zip_parts(archive) {
        Some(parts) => {
            let files = parts.iter().map(std::fs::File::open).collect::<std::io::Result<Vec<_>>>()?;
            Ok(Box::new(kpack_format::Spanned::new(files)?))
        }
        None => open_src(archive),
    }
}

/// zip 열기, 옛 이름 = 판별 또는 사용자 선택, 판별 실패 = 기본값 (D3.25)
pub(super) fn open_zip(src: &mut Src, archive: &str) -> Result<Box<dyn Arch>, KError> {
    let zip = match zip_parts(archive) {
        Some(parts) => {
            let files = parts.iter().map(std::fs::File::open).collect::<std::io::Result<Vec<_>>>()?;
            let mut sp = kpack_format::Spanned::new(files)?;
            let starts = sp.starts().to_vec();
            kpack_format::Zip::open_spanned(&mut BufReader::with_capacity(1 << 16, &mut sp), &starts)?
        }
        None => kpack_format::Zip::open(&mut BufReader::with_capacity(1 << 16, &mut *src))?,
    };
    let legacy: Vec<&[u8]> = zip.entries().iter().filter(|e| e.utf8_name.is_none() && !e.raw_name.is_ascii()).map(|e| e.raw_name.as_slice()).collect();
    let enc = (!legacy.is_empty()).then(|| legacy_enc(legacy, archive).unwrap_or_else(crate::names::fallback));
    let known = !zip.recovered();
    let ents = zip
        .entries()
        .iter()
        .map(|e| {
            let name = match (&e.utf8_name, enc) {
                (Some(u), _) => u.clone(),
                (None, Some(x)) => x.decode(&e.raw_name),
                (None, None) => e.name_lossy(),
            };
            Ent {
                path: clean(&name),
                is_dir: e.is_dir,
                size: e.size,
                size_known: known && !e.is_dir,
                packed: e.packed,
                mtime: e.mtime.or_else(|| dos_ft(e.dos_time)),
                crc: e.crc,
            }
        })
        .collect();
    Ok(Box::new(ZipArch { zip, ents, enc }))
}

impl Arch for ZipArch {
    fn entries(&self) -> &[Ent] {
        &self.ents
    }

    fn name_encoding(&self) -> Option<NameEnc> {
        self.enc
    }

    fn extract(&self, archive: &str, password: Option<&str>, sink: &mut dyn SzSink) -> Result<(), KError> {
        let encs: Vec<NameEnc> = self.enc.into_iter().collect();
        let cands = password.map(|p| crate::names::password_candidates(p, &encs)).unwrap_or_default();
        let pws: Vec<&[u8]> = cands.iter().map(|v| v.as_slice()).collect();
        let opt = kpack_format::ZipOptions {
            passwords: &pws,
            limits: Limits::default(),
            par: ParOptions { max_memory: PAR_MEMORY, ..ParOptions::default() },
        };
        let mut r = BufReader::with_capacity(1 << 16, zip_src(archive)?);
        self.zip.extract(&mut r, &opt, sink)
    }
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

/// rar 열기, 볼륨 = Rar 가 같은 폴더에서 찾음, 분할(.001) = 조각 이어 한 파일로
pub(super) fn open_rar(archive: &str, password: Option<&str>) -> Result<Box<dyn Arch>, KError> {
    let rar = match crate::volumes::split_base(Path::new(archive)) {
        Some(base) => {
            let parts: Vec<PathBuf> = (1..)
                .map(|i| crate::volumes::volume_name(&base, i))
                .enumerate()
                .take_while(|(k, q)| *k == 0 || q.is_file())
                .map(|(_, q)| q)
                .collect();
            Rar::open_split(&parts, password, Limits::default())?
        }
        None => Rar::open(Path::new(archive), password, Limits::default())?,
    };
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

//! 형식 어댑터 — KPack 형식마다 목록(Ent) + SzSink 해제, 판정은 open 한 곳 (D3.32)
//! 원본 = 파일 또는 .001 볼륨 세트(VolumeReader), 해제마다 다시 엶

use std::io::{BufReader, Read, Seek, SeekFrom};
use std::path::Path;

use kpack_format::{Error as KError, Kind, Limits, ParOptions, SevenZ, SzOptions, SzSink, TarKind, TarReader};

use crate::error::ZipManiaError;
use crate::names::NameEnc;

/// 병렬 해제 중 블록 메모리 어림 상한
pub(super) const PAR_MEMORY: u64 = 512 << 20;

/// 원본 입력
pub(super) trait Rs: Read + Seek + Send {}
impl<T: Read + Seek + Send> Rs for T {}
pub(super) type Src = Box<dyn Rs>;

/// 원본 열기, .001 = 볼륨 이어 읽기
pub(super) fn open_src(archive: &str) -> std::io::Result<Src> {
    let p = Path::new(archive);
    if crate::volumes::split_base(p).is_some() {
        return Ok(Box::new(crate::volumes::VolumeReader::open(p)?));
    }
    Ok(Box::new(std::fs::File::open(p)?))
}

/// 목록 항목 하나, mtime = FILETIME, size_known = 크기 대조 가능(정본 크기)
#[derive(Debug, Clone, Default)]
pub(super) struct Ent {
    pub path: String,
    pub is_dir: bool,
    pub size: u64,
    pub size_known: bool,
    pub packed: u64,
    pub mtime: Option<u64>,
    pub crc: Option<u32>,
}

/// 열린 아카이브
pub(super) trait Arch: Send {
    fn entries(&self) -> &[Ent];
    /// 해제 → sink, Err = 전역 오류(암호 없음, 입력 io, sink 의 io)
    fn extract(&self, archive: &str, password: Option<&str>, sink: &mut dyn SzSink) -> Result<(), KError>;
    /// 옛 인코딩 이름의 현재 인코딩, 해당 없음 = None (D3.25)
    fn name_encoding(&self) -> Option<NameEnc> {
        None
    }
}

/// 열기 결과, 열림 또는 형식은 알지만 못 엶(구조 손상, 이유)
pub(super) enum Opened {
    Mine(Box<dyn Arch>),
    Refused(String),
}

/// 열기 오류 → ZipManiaError
pub(super) fn open_err(e: KError, password: Option<&str>) -> ZipManiaError {
    match e {
        KError::NeedPassword => crate::error::classify_open_failure(true, false),
        KError::WrongPassword => crate::error::classify_open_failure(true, password.is_some()),
        KError::Io(e) => ZipManiaError::new("io_error", format!("아카이브를 읽지 못했습니다: {e}")),
        e => ZipManiaError::new("corrupt", format!("아카이브가 손상되었습니다: {e}")),
    }
}

/// 판정 지점, 확장자 형식 → 내용 서명 형식 차례, 아는 형식 없음 = unsupported
pub(super) fn open(archive: &str, password: Option<&str>) -> Result<Opened, ZipManiaError> {
    let io = |e: std::io::Error| ZipManiaError::new("io_error", format!("아카이브를 열지 못했습니다: {e}"));
    let mut src = open_src(archive).map_err(io)?;
    let base = crate::volumes::split_base(Path::new(archive))
        .map(|b| b.to_string_lossy().into_owned())
        .unwrap_or_else(|| archive.to_string());
    let mut head = Vec::with_capacity(kpack_format::HEAD_LEN);
    src.by_ref().take(kpack_format::HEAD_LEN as u64).read_to_end(&mut head).map_err(io)?;
    let mut cand: Vec<Kind> = Vec::new();
    for k in [kpack_format::kind_for_ext(&crate::formats::ext_of(&base)), kpack_format::detect(&head)].into_iter().flatten() {
        if !cand.contains(&k) {
            cand.push(k);
        }
    }
    let mut why: Option<String> = None;
    // 끝 = Some(결과), 다음 후보 = None
    let decide = |r: Result<Box<dyn Arch>, KError>, why: &mut Option<String>| -> Option<Result<Opened, ZipManiaError>> {
        match r {
            Ok(a) => Some(Ok(Opened::Mine(a))),
            Err(KError::Io(e)) => Some(Err(io(e))),
            Err(e @ (KError::NeedPassword | KError::WrongPassword)) => Some(Err(open_err(e, password))),
            Err(e) => {
                *why = Some(e.to_string());
                None
            }
        }
    };
    let ext = crate::formats::ext_of(&base);
    if super::fmts::is_rar(&ext, &head) {
        if let Some(x) = decide(super::fmts::open_rar(archive, password), &mut why) {
            return x;
        }
    }
    src.seek(SeekFrom::Start(0)).map_err(io)?;
    if let Some(r) = super::fmts::open_by_ext(&ext, &mut src, archive) {
        if let Some(x) = decide(r, &mut why) {
            return x;
        }
    }
    for k in cand {
        src.seek(SeekFrom::Start(0)).map_err(io)?;
        if let Some(x) = decide(open_kind(k, &mut src, archive, &base, password), &mut why) {
            return x;
        }
    }
    match why {
        Some(w) => Ok(Opened::Refused(w)),
        None => Err(ZipManiaError::new("unsupported", "지원하지 않는 형식입니다.")),
    }
}

fn open_kind(k: Kind, src: &mut Src, archive: &str, base: &str, password: Option<&str>) -> Result<Box<dyn Arch>, KError> {
    let packed = src.seek(SeekFrom::End(0))?;
    src.seek(SeekFrom::Start(0))?;
    Ok(match k {
        Kind::SevenZ => Box::new(Sz::open(src, password)?),
        Kind::Tar => Box::new(Tar::open(src, archive)?),
        Kind::Zip => super::fmts::open_zip(src, archive)?,
        Kind::Xz | Kind::Gzip | Kind::Bzip2 | Kind::Zstd | Kind::Compress | Kind::LzmaAlone => Box::new(Single::open(k, src, base, packed)?),
        _ => super::fmts::open_one(k, src, archive)?,
    })
}

/// FILETIME 변환
pub(super) fn unix_ft(sec: i64) -> Option<u64> {
    (sec > 0).then(|| (sec as u64 + 11_644_473_600) * 10_000_000)
}

/// 이름 정리, 구분자 /, 폴더 끝 / 제거
pub(super) fn clean(name: &str) -> String {
    name.replace('\\', "/").trim_end_matches('/').to_string()
}

// ─────────────────────────── 7z ───────────────────────────

struct Sz {
    sz: SevenZ,
    ents: Vec<Ent>,
}

impl Sz {
    fn open(src: &mut Src, password: Option<&str>) -> Result<Sz, KError> {
        let sz = SevenZ::open(src, password, Limits::default())?;
        let ents = sz
            .entries()
            .iter()
            .map(|e| Ent {
                path: clean(&e.name),
                is_dir: e.is_dir,
                size: e.size,
                size_known: true,
                packed: 0,
                mtime: e.mtime,
                crc: e.crc,
            })
            .collect();
        Ok(Sz { sz, ents })
    }
}

impl Arch for Sz {
    fn entries(&self) -> &[Ent] {
        &self.ents
    }

    fn extract(&self, archive: &str, password: Option<&str>, sink: &mut dyn SzSink) -> Result<(), KError> {
        let src = open_src(archive)?;
        let opt = SzOptions {
            password,
            limits: Limits::default(),
            par: ParOptions { max_memory: PAR_MEMORY, ..ParOptions::default() },
        };
        self.sz.extract(BufReader::with_capacity(1 << 16, src), &opt, sink)
    }
}

// ─────────────────────────── 단일 스트림 ───────────────────────────

/// 항목 하나짜리 압축 스트림(xz, gz, bz2, zst, Z, lzma)
struct Single {
    kind: Kind,
    ents: [Ent; 1],
}

impl Single {
    fn open(kind: Kind, src: &mut Src, base: &str, packed: u64) -> Result<Single, KError> {
        let mut e = Ent { path: crate::formats::derived_entry_name(base), packed, ..Ent::default() };
        match kind {
            Kind::Xz => {
                let info = kpack_format::probe_xz(src)?;
                e.size = info.size;
                e.size_known = true;
            }
            Kind::Gzip => {
                let h = kpack_format::read_gz_header(BufReader::new(&mut *src))?;
                if let Some(n) = h.name.filter(|n| !n.is_empty()) {
                    let n = String::from_utf8(n.clone()).unwrap_or_else(|_| crate::names::fallback().decode(&n));
                    if let Some(leaf) = n.rsplit(['/', '\\']).next().filter(|s| !s.is_empty()) {
                        e.path = leaf.to_string();
                    }
                }
                e.mtime = unix_ft(i64::from(h.mtime));
                if packed >= 18 {
                    let mut t = [0u8; 4];
                    src.seek(SeekFrom::End(-4))?;
                    src.read_exact(&mut t)?;
                    e.size = u64::from(u32::from_le_bytes(t));
                }
            }
            Kind::LzmaAlone => {
                let (_, size) = kpack_format::read_lzma_header(BufReader::new(&mut *src))?;
                if let Some(s) = size {
                    e.size = s;
                    e.size_known = true;
                }
            }
            Kind::Bzip2 | Kind::Zstd | Kind::Compress => {
                let mut h = [0u8; 4];
                src.read_exact(&mut h).map_err(|_| KError::Truncated)?;
                let ok = match kind {
                    Kind::Bzip2 => &h[..3] == b"BZh",
                    Kind::Compress => h[..2] == [0x1F, 0x9D],
                    _ => true,
                };
                if !ok {
                    return Err(KError::Data("signature"));
                }
            }
            _ => return Err(KError::Unsupported("kind")),
        }
        Ok(Single { kind, ents: [e] })
    }

    fn reader(&self, src: Src) -> Result<Box<dyn Read + Send>, KError> {
        let par = ParOptions { max_memory: PAR_MEMORY, ..ParOptions::default() };
        if self.kind == Kind::Xz {
            return Ok(Box::new(kpack_format::open_xz(src, par, Limits::default())?));
        }
        let b = BufReader::with_capacity(1 << 16, src);
        Ok(match self.kind {
            Kind::Gzip => Box::new(kpack_format::GzReader::new(b)?),
            Kind::Bzip2 => Box::new(kpack_format::open_bz2(b, par)?),
            Kind::Zstd => Box::new(kpack_format::ZstdReader::new(b, Limits::default())?),
            Kind::Compress => Box::new(kpack_format::ZReader::new(b)?),
            Kind::LzmaAlone => Box::new(kpack_format::LzmaAloneReader::new(b, Limits::default())?),
            _ => return Err(KError::Unsupported("kind")),
        })
    }
}

/// Read 오류 → 코덱 오류(데이터) 또는 입력 io
fn read_err(e: std::io::Error) -> KError {
    match KError::from_io_ref(&e) {
        Some(_) => match e.into_inner().map(|b| b.downcast::<KError>()) {
            Some(Ok(k)) => *k,
            _ => KError::Data("decode"),
        },
        None if e.kind() == std::io::ErrorKind::UnexpectedEof => KError::Truncated,
        None => KError::Io(e),
    }
}

/// r → sink(항목 index), 데이터 오류 = 그 항목 결과, 입력 io/sink 오류 = 전역, buf = 재사용 버퍼
fn pump(r: &mut dyn Read, index: usize, sink: &mut dyn SzSink, buf: &mut Vec<u8>) -> Result<(), KError> {
    sink.start(index)?;
    if buf.is_empty() {
        buf.resize(1 << 20, 0);
    }
    loop {
        match r.read(buf) {
            Ok(0) => break,
            Ok(n) => sink.data(&buf[..n])?,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e) => match read_err(e) {
                KError::Io(e) => return Err(KError::Io(e)),
                k => {
                    sink.finish(index, Err(k))?;
                    return Ok(());
                }
            },
        }
    }
    sink.finish(index, Ok(()))?;
    Ok(())
}

impl Arch for Single {
    fn entries(&self) -> &[Ent] {
        &self.ents
    }

    fn extract(&self, archive: &str, _password: Option<&str>, sink: &mut dyn SzSink) -> Result<(), KError> {
        if !sink.wanted(0) {
            return Ok(());
        }
        let src = open_src(archive)?;
        match self.reader(src) {
            Ok(mut r) => pump(&mut r, 0, sink, &mut Vec::new()),
            Err(KError::Io(e)) => Err(KError::Io(e)),
            Err(e) => {
                sink.start(0)?;
                sink.finish(0, Err(e))?;
                Ok(())
            }
        }
    }
}

// ─────────────────────────── tar ───────────────────────────

struct Tar {
    ents: Vec<Ent>,
    enc: Option<NameEnc>,
}

/// tar 이름 바이트 → 문자열, UTF-8 아니면 enc
fn tar_name(raw: &[u8], utf8: bool, enc: Option<NameEnc>) -> String {
    match (utf8, std::str::from_utf8(raw), enc) {
        (true, _, _) | (_, Ok(_), _) => String::from_utf8_lossy(raw).into_owned(),
        (_, Err(_), Some(e)) => e.decode(raw),
        (_, Err(_), None) => String::from_utf8_lossy(raw).into_owned(),
    }
}

/// tar 표시 이름들 + 옛 이름 인코딩, 목록과 편집이 같은 규칙
pub(super) fn tar_names(raw: &[kpack_format::TarEntry], archive: &str) -> (Vec<String>, Option<NameEnc>) {
    let legacy: Vec<&[u8]> = raw.iter().filter(|e| !e.path_utf8 && std::str::from_utf8(&e.path).is_err()).map(|e| e.path.as_slice()).collect();
    let enc = if legacy.is_empty() {
        None
    } else {
        crate::names::override_for(archive).or_else(|| crate::names::detect(legacy))
    };
    (raw.iter().map(|e| clean(&tar_name(&e.path, e.path_utf8, enc))).collect(), enc)
}

impl Tar {
    fn open(src: &mut Src, archive: &str) -> Result<Tar, KError> {
        let mut rd = TarReader::new_seekable(BufReader::with_capacity(1 << 16, &mut *src));
        let mut raw = Vec::new();
        while let Some(e) = rd.next_entry()? {
            raw.push(e);
        }
        let (names, enc) = tar_names(&raw, archive);
        let ents = raw
            .iter()
            .zip(names)
            .map(|(e, path)| {
                let link = e.kind == TarKind::Symlink;
                let size = if link { e.link.as_ref().map_or(0, |l| l.len() as u64) } else if e.kind == TarKind::File { e.size } else { 0 };
                Ent {
                    path,
                    is_dir: e.kind == TarKind::Dir,
                    size,
                    size_known: true,
                    packed: size,
                    mtime: e.mtime.and_then(unix_ft),
                    crc: None,
                }
            })
            .collect();
        Ok(Tar { ents, enc })
    }
}

impl Arch for Tar {
    fn entries(&self) -> &[Ent] {
        &self.ents
    }

    fn name_encoding(&self) -> Option<NameEnc> {
        self.enc
    }

    fn extract(&self, archive: &str, _password: Option<&str>, sink: &mut dyn SzSink) -> Result<(), KError> {
        let src = open_src(archive)?;
        let mut rd = TarReader::new_seekable(BufReader::with_capacity(1 << 16, src));
        let mut buf = Vec::new();
        for i in 0..self.ents.len() {
            let e = match rd.next_entry() {
                Ok(Some(e)) => e,
                Ok(None) => return Err(KError::Truncated),
                Err(KError::Io(e)) => return Err(KError::Io(e)),
                Err(err) => {
                    // 구조 손상 = 남은 고른 항목 전부 실패
                    for j in i..self.ents.len() {
                        if sink.wanted(j) {
                            sink.start(j)?;
                            sink.finish(j, Err(KError::Data("tar header")))?;
                        }
                    }
                    let _ = err;
                    return Ok(());
                }
            };
            if !sink.wanted(i) {
                continue;
            }
            match e.kind {
                TarKind::Symlink => {
                    sink.start(i)?;
                    sink.data(e.link.as_deref().unwrap_or_default())?;
                    sink.finish(i, Ok(()))?;
                }
                TarKind::File => pump(&mut rd, i, sink, &mut buf)?,
                _ => {
                    sink.start(i)?;
                    sink.finish(i, Ok(()))?;
                }
            }
        }
        Ok(())
    }
}

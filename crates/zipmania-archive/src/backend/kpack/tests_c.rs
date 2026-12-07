//! 디스크 이미지, 확장자 미상 시험 — iso, udf, img, dmg 를 7z.dll 과 같게 읽는지, 확장자 없는 파일 판정 (D3.35)

use super::arch::{open, Opened};
use super::tests_b::cross;
use super::tests_sz::{bin, no_cancel, opts, status, sz, text, z, Tmp};
use super::*;
use std::path::PathBuf;
use std::process::Command;

fn kpack_data(rel: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../../../Component/Rust/KPack/crates").join(rel)
}

/// IMAPI2FS 로 이미지 만들기, fs 비트 1 ISO9660, 2 Joliet, 4 UDF
const PS: &str = r#"param([string]$src, [string]$out, [int]$fs)
$ErrorActionPreference = 'Stop'
Add-Type -TypeDefinition @'
using System;
using System.IO;
using System.Runtime.InteropServices;
using System.Runtime.InteropServices.ComTypes;
public static class ZmIso {
  public static void Save(object o, string path) {
    IStream s = (IStream)o;
    using (var f = File.Create(path)) {
      byte[] buf = new byte[1 << 20];
      IntPtr p = Marshal.AllocHGlobal(4);
      try {
        while (true) {
          s.Read(buf, buf.Length, p);
          int n = Marshal.ReadInt32(p);
          if (n <= 0) break;
          f.Write(buf, 0, n);
        }
      } finally { Marshal.FreeHGlobal(p); }
    }
  }
}
'@
$img = New-Object -ComObject IMAPI2FS.MsftFileSystemImage
$img.FileSystemsToCreate = $fs
$img.VolumeName = 'ZMTEST'
$img.Root.AddTree($src, $false)
$res = $img.CreateResultImage()
[ZmIso]::Save($res.ImageStream, $out)
"#;

fn imapi(t: &Tmp, out: &str, fs: u32) {
    std::fs::write(t.0.join("mk.ps1"), PS).unwrap();
    let o = Command::new("powershell.exe")
        .args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-File", "mk.ps1", "-src", &t.s("src"), "-out", &t.s(out), "-fs", &fs.to_string()])
        .current_dir(&t.0)
        .output()
        .unwrap();
    assert!(o.status.success(), "imapi {out}: {}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
}

fn put_src(t: &Tmp) {
    for (k, v) in [("a.txt", b"iso-data".to_vec()), ("sub/b.bin", text(300_000, 4)), ("한글/문서.txt", "안녕".as_bytes().to_vec())] {
        let p = t.0.join("src").join(k);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, v).unwrap();
    }
}

#[test]
fn iso_udf_를_7z_dll_과_같게_읽는다() {
    let t = Tmp::new("c_iso");
    put_src(&t);
    imapi(&t, "joliet.iso", 3);
    imapi(&t, "plain.iso", 1);
    imapi(&t, "only.udf", 4);
    for f in ["joliet.iso", "plain.iso", "only.udf"] {
        assert!(cross(&t, &t.s(f), None) >= 5, "{f}");
    }
    // ISO + UDF 다리 = UDF 먼저 (7-Zip 과 같은 차례), 내용은 같음
    imapi(&t, "bridge.iso", 7);
    let arc = t.s("bridge.iso");
    let names: Vec<String> = Kpack::new().list(&arc, None).unwrap().into_iter().map(|e| e.path).collect();
    assert!(names.contains(&"한글/문서.txt".to_string()), "{names:?}");
    let dest = t.s("o_bridge");
    assert_eq!(status(&Kpack::new().extract(&opts(&arc, &dest, None), &mut |_| {}, no_cancel())), "ok");
    assert_eq!(std::fs::read(Path::new(&dest).join("sub/b.bin")).unwrap(), text(300_000, 4));
}

#[test]
fn img_를_7z_dll_과_같게_읽는다() {
    let t = Tmp::new("c_img");
    // KPack 표본의 FAT32 VHD → 7z.exe 로 원시 디스크(MBR) → 그 안의 FAT 분할
    std::fs::copy(kpack_data("kpack-format/tests/data/vdisk/real.7z"), t.0.join("real.7z")).unwrap();
    z(&t, &["e", "-y", "real.7z", "p.vhd"]);
    z(&t, &["e", "-y", "-tvhd", "-odisk", "p.vhd"]);
    let raw = std::fs::read_dir(t.0.join("disk")).unwrap().flatten().next().unwrap().path();
    std::fs::rename(&raw, t.0.join("disk.img")).unwrap();
    // MBR 원시 디스크 = 7z.dll 은 못 엶(img 후보에 MBR 없음), 우리는 분할 목록
    let parts = Kpack::new().list(&t.s("disk.img"), None).unwrap();
    assert!(!parts.is_empty() && parts.iter().all(|e| !e.is_dir), "{parts:?}");
    assert!(sz().list(&t.s("disk.img"), None).is_err());
    z(&t, &["e", "-y", "-tmbr", "-opart", "disk.img"]);
    let fat = std::fs::read_dir(t.0.join("part")).unwrap().flatten().max_by_key(|e| e.metadata().unwrap().len()).unwrap().path();
    std::fs::rename(&fat, t.0.join("fat.img")).unwrap();
    assert!(cross(&t, &t.s("fat.img"), None) > 10);
}

#[test]
fn dmg_를_7z_dll_과_같게_읽는다() {
    let t = Tmp::new("c_dmg");
    for f in ["hfs_UDZO.dmg", "fat_UDZO.dmg", "apfs_ULFO.dmg", "hfs_UDBZ.dmg"] {
        std::fs::copy(kpack_data("kpack-format/tests/data/dmg").join(f), t.0.join(f)).unwrap();
        assert!(cross(&t, &t.s(f), None) >= 1, "{f}");
    }
}

#[test]
fn 확장자_없는_파일은_내용으로_판정한다() {
    let t = Tmp::new("c_noext");
    put_src(&t);
    z(&t, &["a", "-y", "-t7z", "a.7z", "src"]);
    z(&t, &["a", "-y", "-tzip", "a.zip", "src"]);
    std::fs::rename(t.0.join("a.7z"), t.0.join("seven")).unwrap();
    std::fs::rename(t.0.join("a.zip"), t.0.join("zipped")).unwrap();
    std::fs::copy(kpack_data("kpack-rar/tests/data/rarfile/rar5-subdirs.rar"), t.0.join("rarred")).unwrap();
    let r = crate::backend::Router::new(bin(crate::backend::sevenzip::ffi::LIB_FILE));
    for f in ["seven", "zipped", "rarred"] {
        let arc = t.s(f);
        assert_eq!(r.for_archive(&arc).id(), "kpack", "{f}");
        let n = r.for_archive(&arc).list(&arc, None).unwrap().len();
        assert!(n >= 1, "{f}");
        let dest = t.s(&format!("o_{f}"));
        assert_eq!(status(&r.for_archive(&arc).extract(&opts(&arc, &dest, None), &mut |_| {}, no_cancel())), "ok", "{f}");
    }
    // 7z, rar 은 우리 몫, zip 은 아직 7z.dll 로 위임 (14d)
    assert!(matches!(open(&t.s("seven"), None), Ok(Opened::Mine(_))));
    assert!(matches!(open(&t.s("rarred"), None), Ok(Opened::Mine(_))));
    assert!(matches!(open(&t.s("zipped"), None), Ok(Opened::Delegate(_))));
    assert_eq!(std::fs::read(t.0.join("o_seven/src/sub/b.bin")).unwrap(), text(300_000, 4));
    // 모르는 내용 = 실패 (작업 거부)
    std::fs::write(t.0.join("junk"), b"not an archive at all").unwrap();
    assert!(r.for_archive(&t.s("junk")).list(&t.s("junk"), None).is_err());
}

#[test]
fn 라우터가_이미지와_미상을_kpack_에_준다() {
    let r = crate::backend::Router::new(bin(crate::backend::sevenzip::ffi::LIB_FILE));
    for p in ["x.iso", "x.img", "x.udf", "x.dmg", "x.squashfs", "x.iso.001", "확장자없음", "x.unknownext"] {
        assert_eq!(r.for_archive(p).id(), "kpack", "{p}");
    }
}

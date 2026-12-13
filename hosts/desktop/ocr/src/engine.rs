use super::{Answer, Raster, Recognition, Work, tsv};
use hebi::access::{AccessError, AccessError::*, OcrInput};
use rustix::event::{PollFd, PollFlags, Timespec, poll};
use sha2::{Digest, Sha256};
use std::fs::File;
use std::io::{Read, Write};
use std::os::fd::AsFd;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

const ENG: &str = "7d4322bd2a7749724879683fc3912cb542f19906c83bcc1a52132556427170b2";
const FILES: &[(&str, &str)] = &[
    (
        "bin/tesseract",
        "9f831cab7525c3dab04af41bda35182af7ea1df9dceeaaa2f3bf207ac45c06a5",
    ),
    ("share/tesseract-ocr/5/tessdata/eng.traineddata", ENG),
    (
        "lib/x86_64-linux-gnu/libtesseract.so.5",
        "0d3b71cd757860c6639918c1b2d9407c8652ee22babc8d5c5f18cc35dde6334b",
    ),
    (
        "lib/x86_64-linux-gnu/liblept.so.5",
        "b31a50179665871ddb6bdbcfeefc8673febaa29a006e78136024d4083b6ee5e5",
    ),
    (
        "lib/x86_64-linux-gnu/libarchive.so.13",
        "2d8605282b26359a0994017373bff09fc7c9a6ed9ab7e1a4fd980b8ffcf1cd40",
    ),
    (
        "lib/x86_64-linux-gnu/libgif.so.7",
        "70ac81372d0ddbdf03dbdd7a9f994df625928cedf794b7c0a06c9eac27a4edc3",
    ),
    (
        "lib/x86_64-linux-gnu/libopenjp2.so.7",
        "9aa81aa33ee42fb2a58ba81483607c086455fb14d6da5b073165644e87a8cea1",
    ),
];

struct Worker<'a> {
    work: &'a Work,
    deadline: Instant,
}

impl Worker<'_> {
    fn check(&self) -> Result<(), AccessError> {
        self.work.cancel.check().map_err(|_| Stale)?;
        if Instant::now() >= self.deadline {
            return Err(OverBudget);
        }
        Ok(())
    }

    fn launch(&self, root: &Path, dpi: u16) -> Result<Child, AccessError> {
        // No shell, inherited loader/config overrides, home, writable mounts,
        // network or fallback to an unverified host installation.
        let mut cmd = Command::new("/usr/bin/nice");
        cmd.env_clear()
            .args(["-n", "10", "/usr/bin/prlimit"])
            .args(["--as=536870912", "--core=0", "--fsize=0", "--"])
            .args([
                "/usr/bin/bwrap",
                "--unshare-net",
                "--unshare-pid",
                "--unshare-ipc",
            ])
            .args(["--as-pid-1", "--die-with-parent", "--cap-drop", "ALL"])
            .args(["--ro-bind", "/usr/lib", "/lib"])
            .args(["--ro-bind", "/usr/lib64", "/lib64"]);
        for &(path, expected) in FILES {
            let path = root.join("usr").join(path);
            let mut file = File::open(&path).map_err(|_| MissingHostSupport)?;
            let mut hash = Sha256::new();
            let mut buf = [0; 65536];
            loop {
                self.check()?;
                let n = file.read(&mut buf).map_err(|_| MissingHostSupport)?;
                if n == 0 {
                    break;
                }
                hash.update(&buf[..n]);
            }
            if format!("{:x}", hash.finalize()) != expected {
                return Err(MissingHostSupport);
            }
            let target = Path::new("/ocr").join(path.file_name().unwrap());
            cmd.arg("--ro-bind").arg(path).arg(target);
        }
        self.check()?;
        cmd.args(["--remount-ro", "/"])
            .args(["--setenv", "LD_LIBRARY_PATH", "/ocr"])
            .args(["--setenv", "OMP_THREAD_LIMIT", "1"])
            .args(["--", "/ocr/tesseract", "stdin", "stdout"])
            .args([
                "--tessdata-dir",
                "/ocr",
                "-l",
                "eng",
                "--oem",
                "1",
                "--psm",
                "6",
            ])
            .args(["--dpi", &dpi.to_string(), "-c", "tessedit_create_tsv=1"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|_| MissingHostSupport)
    }

    fn wait(&self, fd: &impl AsFd, flags: PollFlags) -> Result<(), AccessError> {
        let timeout = Timespec {
            tv_sec: 0,
            tv_nsec: 5_000_000,
        };
        loop {
            self.check()?;
            match poll(&mut [PollFd::new(fd, flags)], Some(&timeout)) {
                Ok(0) | Err(rustix::io::Errno::INTR) => continue,
                Ok(_) => return Ok(()),
                Err(_) => return Err(MissingHostSupport),
            }
        }
    }

    fn exchange(&self, child: &mut Child, input: &OcrInput) -> Result<Vec<u8>, AccessError> {
        let region = input.region;
        let header = format!("P5\n{} {}\n255\n", region.width, region.height);
        let mut stdin = child.stdin.take().ok_or(MissingHostSupport)?;
        // Linux pipe readiness guarantees space for PIPE_BUF bytes. There is
        // only one writer. Never block cancellation on a large write or read.
        for data in [header.as_bytes(), input.pixels.as_slice()] {
            for chunk in data.chunks(rustix::pipe::PIPE_BUF) {
                self.wait(&stdin, PollFlags::OUT)?;
                stdin.write_all(chunk).map_err(|_| MissingHostSupport)?;
            }
        }
        drop(stdin);
        self.work.running.store(true, Ordering::Relaxed);
        let stdout = child.stdout.as_mut().ok_or(MissingHostSupport)?;
        let mut tsv = Vec::new();
        let mut buf = [0; 16384];
        loop {
            self.wait(stdout, PollFlags::IN)?;
            let n = stdout.read(&mut buf).map_err(|_| MissingHostSupport)?;
            if n == 0 {
                break;
            }
            if tsv.len() + n > 1 << 20 {
                return Err(OverBudget);
            }
            tsv.extend_from_slice(&buf[..n]);
        }
        while child.try_wait().map_err(|_| MissingHostSupport)?.is_none() {
            self.check()?;
            std::thread::sleep(Duration::from_millis(5));
        }
        Ok(tsv)
    }
}

pub(super) fn run(root: &Path, raster: Raster, input: &OcrInput, work: &Work) -> Answer {
    let worker = Worker {
        work,
        deadline: Instant::now() + Duration::from_secs(15),
    };
    let mut child = worker.launch(root, raster.dpi)?;
    let output = worker.exchange(&mut child, input);
    if output.is_err() {
        let _ = child.kill();
    }
    let status = child.wait();
    work.running.store(false, Ordering::Relaxed);
    let bytes = output?;
    if !status.map_err(|_| MissingHostSupport)?.success() {
        return Err(MissingHostSupport);
    }
    worker.check()?;
    let words = tsv::parse(&bytes, input.region)?;
    let pixels_sha256 = Sha256::digest(&input.pixels).into();
    worker.check()?;
    Ok(Recognition {
        raster,
        crop: input.region,
        pixels_sha256,
        engine: "Tesseract 5.3.4 (5.3.4-1build5)",
        language: "eng",
        model_sha256: ENG,
        words,
    })
}

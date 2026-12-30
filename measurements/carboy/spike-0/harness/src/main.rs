//! The command of carboy spike 0. Prints one run as JSON on standard output, for ledgerbook.

use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Instant;

use carboy_spike_0::{Error, Host, Image, ReadReport, Sentry, pack, walk_and_read};

const USAGE: &str = "usage:
  spike-0 pack TREE IMAGE                      pack the folder TREE into IMAGE
  spike-0 read --host TREE --check IMAGE       the host's calls; the checksum must match IMAGE's
  spike-0 read --image IMAGE [--no-read-set]   the same calls answered from the mapped IMAGE

Each prints one JSON object. Exit codes: 0 done, 1 file system, 2 usage or bad image,
3 the bytes read do not match the checksum packed in the image.";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match run(&args) {
        Ok(json) => {
            println!("{json}");
            ExitCode::SUCCESS
        }
        Err(Failure::Usage(why)) => {
            eprintln!("spike-0: {why}\n{USAGE}");
            ExitCode::from(2)
        }
        Err(Failure::Spike(e)) => {
            eprintln!("spike-0: {e}");
            ExitCode::from(match e {
                Error::Io(_) => 1,
                Error::ChecksumMismatch { .. } => 3,
                _ => 2,
            })
        }
    }
}

enum Failure {
    Usage(&'static str),
    Spike(Error),
}

impl From<Error> for Failure {
    fn from(e: Error) -> Self {
        Failure::Spike(e)
    }
}

fn run(args: &[String]) -> Result<String, Failure> {
    let a: Vec<&str> = args.iter().map(String::as_str).collect();
    match a.as_slice() {
        ["--help"] | ["-h"] => Ok(USAGE.to_string()),
        ["pack", tree, image] => {
            let t = Instant::now();
            let r = pack(&PathBuf::from(tree), &PathBuf::from(image))?;
            let ms = t.elapsed().as_secs_f64() * 1e3;
            Ok(format!(
                "{{\"entries\": {}, \"image_bytes\": {}, \"pack_ms\": {:.3}, \"checksum\": \"{:016x}\"}}",
                r.entries, r.image_bytes, ms, r.checksum
            ))
        }
        ["read", "--host", tree, "--check", image] => {
            let expected = Image::open(&PathBuf::from(image))?.checksum();
            let mut host = Host::new(&PathBuf::from(tree));
            let r = walk_and_read(&mut host)?;
            check(&r, expected)?;
            Ok(report("host", &r, None))
        }
        ["read", "--image", image, rest @ ..] => {
            let read_set = match rest {
                [] => true,
                ["--no-read-set"] => false,
                _ => return Err(Failure::Usage("unknown option after --image IMAGE")),
            };
            let t = Instant::now();
            let img = Image::open(&PathBuf::from(image))?;
            let open_ms = t.elapsed().as_secs_f64() * 1e3;
            let expected = img.checksum();
            let mut sentry = Sentry::new(img, read_set);
            let mut r = walk_and_read(&mut sentry)?;
            check(&r, expected)?;
            if sentry.read_count().is_some_and(|read| read != r.files) {
                return Err(Failure::Spike(Error::BadImage(
                    "read set does not hold every file read",
                )));
            }
            r.total_ms += open_ms;
            Ok(report("image", &r, Some(read_set)))
        }
        _ => Err(Failure::Usage("unknown command")),
    }
}

fn check(r: &ReadReport, expected: u64) -> Result<(), Error> {
    if r.checksum != expected {
        return Err(Error::ChecksumMismatch {
            expected,
            actual: r.checksum,
        });
    }
    Ok(())
}

fn report(way: &str, r: &ReadReport, read_set: Option<bool>) -> String {
    let per_file_ns = r.total_ms * 1e6 / r.files.max(1) as f64;
    let per_call_ns = r.total_ms * 1e6 / r.calls.max(1) as f64;
    let rs = match read_set {
        Some(b) => b.to_string(),
        None => "null".into(),
    };
    format!(
        "{{\"way\": \"{way}\", \"files\": {}, \"dirs\": {}, \"bytes\": {}, \"calls\": {}, \
         \"walk_ms\": {:.3}, \"total_ms\": {:.3}, \"per_file_ns\": {:.1}, \"per_call_ns\": {:.1}, \
         \"read_set\": {rs}, \"checksum\": \"{:016x}\"}}",
        r.files,
        r.dirs,
        r.bytes,
        r.calls,
        r.walk_ms,
        r.total_ms,
        per_file_ns,
        per_call_ns,
        r.checksum
    )
}

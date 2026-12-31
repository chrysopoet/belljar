//! Node in a world (the sandbox design's step 6): Node 26 from Wolfi, on the root that
//! the organisation's `measurements/belljar/step-6h/make-root.sh` builds, pinned by its carboy
//! digest. A harness on Node uses an event loop (epoll and event counters), V8's code written at
//! run time, the thread pool, worker threads, child processes over socket pairs, process groups,
//! git, files in a layer, and `fs.watch`. Opt-in: local 30-minute group. Runs on macOS on Apple silicon.

#![cfg(all(target_os = "macos", target_arch = "aarch64"))]

use poet_vm::{Platform, World};
use poet_vm_hvf::HvfPlatform;
use std::sync::{Mutex, MutexGuard};

/// The harness that runs a turn's tool calls, and the plan the tests below give it.
const TURN_JS: &str = include_str!("harness/turn.js");
const PLAN: &str = r#"{"turns":[{"calls":[{"sh":"echo hi"},{"sh":"echo a; exit 3"},{"argv":["/usr/bin/nope"]}]},{"repeat":2,"calls":[{"argv":["/usr/bin/true"]}]}]}"#;

/// The root with Node, and its digest, which `make-root.sh` prints.
const ROOT: &str = "/tmp/poet-vm-6h/node.img";
const ROOT_DIGEST: &str = "52d5ebbae6dc3924ef3fb82d0910426316799aa6c56fd916a231978d2bc2e0cc";

fn root() -> std::path::PathBuf {
    std::env::var_os("POET_VM_NODE_IMAGE").map_or_else(|| ROOT.into(), Into::into)
}

/// One test at a time: Hypervisor.framework allows one VM per process.
static TURN: Mutex<()> = Mutex::new(());

fn turn() -> MutexGuard<'static, ()> {
    TURN.lock().unwrap_or_else(|e| e.into_inner())
}

/// Runs `node` with `args` in a world with a layer; its status and output.
fn node_with(platform: &mut HvfPlatform, program: &[u8], args: &[&str]) -> (i32, String) {
    let layer = std::env::temp_dir().join(format!("poet-vm-node-{}.layer", std::process::id()));
    let _ = std::fs::remove_file(&layer);
    let world = World::new(program.to_vec())
        .image(root())
        .layer(&layer)
        .args(args.iter().map(|a| a.as_bytes().to_vec()).collect());
    let out = platform.run(&world).expect("the world runs");
    let _ = std::fs::remove_file(&layer);
    (
        out.status,
        String::from_utf8_lossy(&out.output).into_owned(),
    )
}

/// Runs `node -e script` in a world with a layer; its status and output.
fn node(platform: &mut HvfPlatform, program: &[u8], script: &str) -> (i32, String) {
    node_with(platform, program, &["/usr/bin/node", "-e", script])
}

/// The harness of `tests/harness/turn.js`, run on a plan in a world: its status and output.
fn run_turn(platform: &mut HvfPlatform, program: &[u8], plan: &str) -> (i32, String) {
    node_with(platform, program, &["/usr/bin/node", "-e", TURN_JS, plan])
}

/// Node's binary from the pinned root: its bytes, after the root's digest is checked.
fn node_program() -> Vec<u8> {
    let path = root();
    let Ok(bytes) = std::fs::read(&path) else {
        panic!("missing Node image at {}", path.display());
    };
    let image = poet_vm_image::Image::open(&bytes).expect("the image opens");
    image.verify().expect("the image is intact");
    let digest: String = image.digest().iter().map(|b| format!("{b:02x}")).collect();
    assert_eq!(digest, ROOT_DIGEST, "the pinned Node root");
    let entry = image
        .find(b"usr/bin/node")
        .expect("a lookup")
        .expect("node in the root");
    image.content(&entry).expect("its bytes").to_vec()
}

#[test]
#[ignore = "local 30 min: needs the Node root of measurements/belljar/step-6h/make-root.sh"]
fn node_runs_what_a_harness_needs() {
    let _turn = turn();
    let program = node_program();
    let mut platform = HvfPlatform::new().expect("the platform");
    let cases = [
        ("console.log(1 + 1)", "2\n"),
        // The event loop's timer, and the thread pool behind a promise of the file system.
        ("setTimeout(() => console.log('timer'), 20)", "timer\n"),
        (
            "require('fs').promises.readFile('/etc/os-release', 'utf8').then(s => console.log(s.split('\\n')[0]))",
            "ID=wolfi\n",
        ),
        // The processors, from `/proc/stat`, as many as the host's.
        (
            "const c = require('os').cpus(); console.log(c.length === require('os').availableParallelism(), c.length > 0, c[0].model)",
            "true true unknown\n",
        ),
        // `fs.watch` of a folder sees a file made and written in it.
        (
            "const fs = require('fs'); fs.mkdirSync('/tmp/w'); const seen = []; const w = fs.watch('/tmp/w', (t, f) => { seen.push(t + ' ' + f); if (t === 'change') { w.close(); console.log(seen.join(',')) } }); fs.writeFileSync('/tmp/w/a', 'x')",
            "rename a,change a\n",
        ),
        // A file written to the layer and read back.
        (
            "const fs = require('fs'); fs.writeFileSync('/tmp/a', 'kept'); console.log(fs.readFileSync('/tmp/a', 'utf8'))",
            "kept\n",
        ),
        (
            "const { Worker } = require('worker_threads'); new Worker('require(\"worker_threads\").parentPort.postMessage(42)', { eval: true }).on('message', m => console.log('worker', m))",
            "worker 42\n",
        ),
        // Child processes: their output through a socket pair, their status, and a kill.
        (
            "console.log(require('child_process').execSync('echo sub').toString().trim())",
            "sub\n",
        ),
        (
            "const c = require('child_process').spawn('/bin/ls', ['/usr']); let o = ''; c.stdout.on('data', d => o += d); c.on('close', x => console.log(o.split('\\n').includes('bin'), x))",
            "true 0\n",
        ),
        (
            "console.log(require('child_process').spawnSync('/bin/sh', ['-c', 'exit 3']).status)",
            "3\n",
        ),
        (
            "const p = require('child_process').spawn('/bin/sleep', ['10']); setTimeout(() => p.kill(), 50); p.on('exit', (c, s) => console.log(c, s))",
            "null SIGTERM\n",
        ),
        (
            "console.log(require('crypto').createHash('sha256').update('x').digest('hex').slice(0, 8))",
            "2d711642\n",
        ),
        // A detached child leads its own session and group, and a kill of the group ends it.
        (
            "const c = require('child_process').spawn('/bin/sh', ['-c', 'echo up; sleep 10'], { detached: true }); c.stdout.once('data', () => process.kill(-c.pid, 'SIGTERM')); c.on('exit', (x, s) => console.log(x, s))",
            "null SIGTERM\n",
        ),
        // 20 commands at once, each through the shell: 21 processes, and 120 pipes of
        // socket pairs.
        (
            "const { exec } = require('child_process'); let d = 0; for (let i = 0; i < 20; i++) exec('echo ' + i, (e, o) => { if (e || o.trim() != String(i)) process.exit(1); if (++d == 20) console.log('all', d) })",
            "all 20\n",
        ),
        // A shell's `wait` for its background commands, which waits in `rt_sigsuspend`.
        (
            "console.log(require('child_process').execSync('sleep 0.1 & sleep 0.05 & wait; echo $?').toString())",
            "0\n\n",
        ),
        // git's commit, whose automatic maintenance goes to the background through setsid.
        (
            "const x = s => require('child_process').execSync(s, { cwd: '/tmp/r' }).toString(); require('fs').mkdirSync('/tmp/r'); x('git init -q && echo hi > f && git add f && git -c user.email=a@b -c user.name=a commit -q -m one'); console.log(x('git log --format=%s'))",
            "one\n\n",
        ),
    ];
    for (script, expected) in cases {
        assert_eq!(
            node(&mut platform, &program, script),
            (0, expected.to_string()),
            "{script}"
        );
    }
}

/// A spawn of a program the root does not hold: libuv's child fails its `execve`, and libuv reaps
/// it with `waitid`, so the spawn answers `ENOENT` and the world goes on.
#[test]
#[ignore = "local 30 min: needs the Node root of measurements/belljar/step-6h/make-root.sh"]
fn node_spawns_a_missing_program_and_gets_its_error() {
    let _turn = turn();
    let program = node_program();
    let mut platform = HvfPlatform::new().expect("the platform");
    let script = "const r = require('child_process').spawnSync('/bin/nope'); console.log(r.error.code, r.status); console.log(require('child_process').spawnSync('/bin/sh', ['-c', 'exit 3']).status)";
    assert_eq!(
        node(&mut platform, &program, script),
        (0, "ENOENT null\n3\n".to_string())
    );
}

/// A scripted turn runs its calls in a world: each call's status, signal, error and output are
/// recorded, the calls after a failed one run, and the run exits 1 because a call failed.
#[test]
#[ignore = "local 30 min: needs the Node root of measurements/belljar/step-6h/make-root.sh"]
fn node_runs_a_scripted_turn_of_tool_calls() {
    let _turn = turn();
    let program = node_program();
    let mut platform = HvfPlatform::new().expect("the platform");
    assert_eq!(
        run_turn(&mut platform, &program, PLAN),
        (
            1,
            concat!(
                r#"{"turns":[[{"status":0,"signal":null,"error":null,"stdout":"hi\n"},"#,
                r#"{"status":3,"signal":null,"error":null,"stdout":"a\n"},"#,
                r#"{"status":null,"signal":null,"error":"ENOENT"}],"#,
                r#"[{"status":0,"signal":null,"error":null,"stdout":""},"#,
                r#"{"status":0,"signal":null,"error":null,"stdout":""}]]}"#,
                "\n",
                "turns: 2, calls: 5, failed: 2\n",
            )
            .to_string()
        )
    );
}

/// The same plan gives the same transcript on each run.
#[test]
#[ignore = "local 30 min: needs the Node root of measurements/belljar/step-6h/make-root.sh"]
fn node_gives_the_same_transcript_for_the_same_plan() {
    let _turn = turn();
    let program = node_program();
    let mut platform = HvfPlatform::new().expect("the platform");
    let first = run_turn(&mut platform, &program, PLAN);
    assert_eq!(run_turn(&mut platform, &program, PLAN), first);
}

// A harness's turns, as poet-vm's tests and measurements run them on Node in a world.
//
// Node runs this with `node -e <this file> <plan>`. The plan is JSON: `turns`, each a list of
// `calls` that run in order, and an optional `repeat` that runs the list that many times. A call
// is `{"argv": [program, ...]}`, a program run directly (one fork and one exec), or `{"sh": cmd}`,
// a command run by `/bin/sh -c`. Every call runs whether an earlier one failed or not.
//
// It prints one JSON line, the result of every call of every turn (`status`, `signal`, `error` as
// libuv names it, and `stdout`), then a summary line. It exits 1 when a call failed.
const { spawnSync } = require('child_process');

const plan = JSON.parse(process.argv[1]);
let calls = 0;
let failed = 0;
const turns = plan.turns.map((turn) => {
  const results = [];
  for (let r = 0; r < (turn.repeat || 1); r++) {
    for (const call of turn.calls) {
      const argv = call.sh !== undefined ? ['/bin/sh', '-c', call.sh] : call.argv;
      const res = spawnSync(argv[0], argv.slice(1), { encoding: 'utf8' });
      calls++;
      if (res.status !== 0 || res.error) failed++;
      results.push({
        status: res.status,
        signal: res.signal,
        error: res.error ? res.error.code : null,
        stdout: res.stdout,
      });
    }
  }
  return results;
});
console.log(JSON.stringify({ turns }));
console.log(`turns: ${plan.turns.length}, calls: ${calls}, failed: ${failed}`);
process.exitCode = failed ? 1 : 0;

# Read ledgerbook summary --json for one fixed belljar-fork-frontier batch.
def require($ok; $why): if $ok then . else error($why) end;
def stats($key; $group):
    [.summaries[] | select(.observation == $key) | .groups[] | select(.group == $group)]
    | require(length == 1; "missing or duplicate \($key) for \($group)")
    | .[0] | require(.not_completed == 0 and .number.count == 5; "incomplete \($group)")
    | .number;
def grade($group; $baseline):
    (stats("decode_ns"; $group).median) as $decode |
    (stats("first_us"; $group).median) as $first |
    (stats("p95_us"; $group).max) as $p95 |
    (stats("charge_mib"; $group).max) as $charge |
    (stats("replies"; $group)) as $replies |
    (stats("failures"; $group).max) as $failed |
    (stats("pressure"; $group)) as $pressure |
    {group: $group, first_us: $first, worst_p95_us: $p95, max_charge_mib: $charge,
     slowdown_percent: (100 * ($decode / $baseline - 1)),
     passed: ($pressure.min == 1 and $pressure.max == 1 and $failed == 0 and
              $replies.min == 80 and $replies.max == 80 and
              $decode > 0 and $decode <= 1.05 * $baseline and
              $first > 0 and $p95 > 0 and $p95 <= 20000 and
              $charge > 0 and $charge <= 512)};
require(.measurement == "belljar-fork-frontier"; "wrong measurement")
| (stats("decode_ns"; "alone-0").median) as $baseline
| (stats("pressure"; "alone-0")) as $pressure
| require($baseline > 0 and $pressure.min == 1 and $pressure.max == 1; "bad control")
| [("serial","two","four","prepared") as $mode | ("1","8") as $size
   | grade($mode + "-" + $size; $baseline)]

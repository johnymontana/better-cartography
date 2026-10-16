# #682 cycle17: format guidance does not establish reliable tasks

The [bounded archive](682-actual-checkpoint17.json) pins source
`bf47d050c45b2328352be3599325d552e6927eeb`, actual model, executable, all attempts,
requests, calls, per-handle usage and saved-state hashes. The wording-only
candidate passes15 SDK/input-admission tests in2 suites (14.278 s), then builds
a fresh runner. The unchanged normalization/engine/guard paths previously pass92
tests at d269ac65; those tests are not claimed as rerun here.

- Rename0/1: actual layer read, then malformed syntax;8.148 s, inputs2534/2820.
- Initial listing0/1: malformed syntax before any actual read;4.866 s, input2614.
- Follow-up after that failed first request1/1: actual view extent read, schema
  inspection and requested layer read, both names, Completed;11.085 s. Inputs
 2437/2639/3256/3542 all fit. This is not a successful continuation after a
  successful initial read. The complete two-turn case remains failed.

Both process cases retain the full saved project JSON, revision38, no effects.
The same pinned local Qwen,4096/512 limits, fixture, prompts and confinement remain.
Cycles12–17 fresh7/8, all follow-ups1/6, rename0/7; follow-ups after a successful
initial read remain0/5. Earlier fresh failures0/3 and the separate debugger
diagnostic failure remain unrescored. Every failure stays visible.

The last headless done is completed for the successful follow-up; the driver
correctly rejects the overall pair because its first requested read failed.
Per-turn #666/#48 witnesses remain necessary; a last successful answer cannot
hide an earlier failed request. No generic format-example benefit for rename
has been established, and it will not be expanded into another plan protocol.

Next bounded experiment: the pinned MLX SDK already supports grammar-guided
required tool calls, while current requests use native allowed/default behavior.
Audit its capability/accounting/cancellation and512-token closing-reserve behavior,
then test it through the same production loop. It must retain current read guards,
explicit completion, literal admission, permissions, locks/revisions, Stop and
unknown/in-flight refusal. No parser repair, budget increase or full-scope native
activation is authorized by these diagnostics. Model and native measurements
remain required; SDK source support alone is not task success.

import Lake
open Lake DSL

package «exact-js-vm-proofs»

/-- Runs `extract_obligations.py --check` so `lake build` fails if any `unsafe`
    block in `js/vm/src/` is outside `raw/ops.rs`, lacks an `OBLIGATION` comment,
    or is not named in `ExactJsRaw/Manifest.lean`. -/
target checkObligations pkg : Unit := do
  let scriptPath := pkg.dir / "extract_obligations.py"
  let out ← IO.Process.output {
    cmd := "python3"
    args := #[scriptPath.toString, "--check"]
    cwd := pkg.dir
  }
  if out.exitCode != 0 then
    error s!"obligation check failed:\n{out.stderr}{out.stdout}"
  return Job.nil

@[default_target]
lean_lib ExactJsRaw where
  extraDepTargets := #[`checkObligations]

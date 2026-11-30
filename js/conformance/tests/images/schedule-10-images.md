The schedule-10 fixture is written by the VM and compiler of fuel schedule 10. Compile
`schedule-8-midrun.js` in module mode, load it into a realm with default limits and session
inputs, and call the export `step` with no arguments and a string result. Encode that
snapshot for `schedule-10-midrun.hex`, as the schedule-5 fixtures are encoded.

The first call answers `4249` at fuel 68,073 and charge 479,503. The program holds each
compiled form of fuel schedule 10 (closures that hold a binding by value, array and native
iteration, fields defined together, functions made in place, object spread) beside a
generator suspended across turns, which that schedule's compiler suspends through its
helper calls. A restored image keeps schedule 10 and the instructions its compiler emitted,
so its three subsequent calls answer and spend as `schedule-10-midrun.expected` records, and
the last call leaves cumulative fuel 219,659, charge 897,491 bytes and image digest
`9f5ebf6745cf3051f7ba59084b37fcf19069ebe28ed27e1358b88723eb1275f5`.

The two schedule-10 lines of `earlier-schedules.tsv` are that compiler's bytes for the
programs of `support/earlier_schedules.rs`, with what their first call gave.

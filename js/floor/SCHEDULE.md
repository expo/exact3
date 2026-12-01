# The fast interpreter's fuel and memory schedule (floor schedule 1)

This is a schedule of its own, numbered apart from the VM's fuel schedules
(LLP 1189 pins those). Its units are not the VM's units: the same program
spends a different amount here, every pinned ledger, fixture and SDK fuel
floor is a reading of the VM's schedule, and none of them is a reading of
this one. What this schedule promises is a bound, not a count that matches.

## Fuel

A run is given a budget of units and stops, with no handler run, at the
first charge the units left do not cover. Each class of work is charged
before it is done:

1. **An instruction**: one unit, charged a block at a time as the block
   begins (the run continues an instruction at a time where a block's
   charge passes the units left, so every budget stops where a unit an
   instruction would). Its unit covers the instruction's own fixed work,
   including a record of up to `INLINE_RECORD` (16) slots it makes.
2. **Words allocated**: one unit for every `PER_UNIT` (16) words a
   built-in or a slow path reserves before it allocates. A word allocated
   past its reservation is charged as its instruction ends.
3. **Elements or code units a built-in visits** (reads, writes, compares,
   copies or converts): one unit for every 16, charged as each is reached
   or, where the count is known first, before the loop. This includes the
   keys of a shape a built-in walks, the records of a prototype chain a
   missed read walks, and the text a conversion copies.
4. **A regular expression's steps**: one unit for every four steps the
   matcher reports to its budget, before it takes them.
5. **A host call**: one unit for the call, and rule 3 for the values it
   carries each way. (The floor has no host seam yet; rule 5 is its charge
   when it has one.)
6. **A collection**: one unit for every 16 words it may read (the words in
   use, which bound what it copies, and the realm's tables, permanent
   records and registers), charged before it starts.

Items below a unit's worth are carried to the next charge within the call,
so a call's charges are the floor of its items over 16, whatever their
grouping. The bound: a run given `b` units does at most `C · b + E` items of
work, where an item is an instruction, a word allocated or collected, an
element or code unit visited, or a matcher step; `C` is
`2 · PER_UNIT + 2 · INLINE_RECORD` (64) and `E` (64) the call's entry.
`tests/fuel.rs` draws programs that do much work in few instructions
(`repeat`, `join`, `sort`, `fill`, large spreads and `apply`, a
pathological regular expression, concatenation, `indexOf`, `JSON.stringify`,
key walks, deep prototype chains, typed arrays) and checks the bound at
every budget from nothing to past the spend, and that block fuel stops
where a unit an instruction stops.

## Memory

The charge is the words in use in the arena: what the last collection kept
plus what was allocated since. Collections come at points the allocation
alone fixes (when the words allocated since the last one pass what it kept,
and at least 32 Ki words), never at a point the limit sets. So the words in
use at every point of a call are the same under every limit, and:

- a call is refused at the first reservation, or the first instruction,
  whose words in use would pass the limit; a call that completes never
  passed it;
- refusal is monotone: a call that completes under a limit completes under
  every larger one, and its least completing limit is its peak words in use.

The price is that a call is refused where garbage, had it been collected
earlier, would have left room: the least completing limit is the peak in
use under the schedule, at most about twice the peak live words plus the
schedule's 32 Ki words. `tests/fuel.rs` checks, over drawn programs at every
limit around their least, that no completed call passed its limit and none
is refused above a limit that completed it.

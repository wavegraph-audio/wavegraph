import WaveGraph.Bytecode

/-!
# What an accepted program can access

Split the schedule at any instruction. The prefix has written `values pre`
buses. The instruction reads strictly below that boundary, and its new
results fit between the boundary and the reported total. Separately, the
sequence of object IDs has no repetitions. A repeated bus is harmless,
but a repeated CALL would advance state twice.
-/

namespace WaveGraph

/-- Bus numbers are consecutive because each instruction appends a range. -/
theorem values_append (pre rest : List Op) :
    values (pre ++ rest) = values pre + values rest := by
  induction pre with
  | nil => simp [values]
  | cons op pre ih => simp [values, ih, Nat.add_assoc]

/-- After a successful step, the suffix starts beyond every new result.
The new set of called objects matters for uniqueness but not for offsets. -/
theorem scan_step {n : Nat} {seen : List UInt8} {op : Op} {rest : List Op}
    (ok : scan n seen (op :: rest) = true) :
    (∀ i ∈ op.reads, i.toNat < n) ∧
    ∃ seen', scan (n + op.writes) seen' rest = true := by
  simp only [scan, Bool.and_eq_true, List.all_eq_true, decide_eq_true_eq] at ok
  refine ⟨ok.1, ?_⟩
  cases h : op.object with
  | none => exact ⟨seen, by simpa [h] using ok.2⟩
  | some id =>
    have tail := ok.2
    simp [h] at tail
    exact ⟨id :: seen, tail.2⟩

/-- Keep the initial offset arbitrary so stripping the first instruction
leaves the same claim for the remainder of the prefix. -/
theorem read_after_write (pre : List Op) (op : Op) (rest : List Op)
    {n : Nat} {seen : List UInt8} (ok : scan n seen (pre ++ op :: rest) = true) :
    ∀ i ∈ op.reads, i.toNat < n + values pre := by
  induction pre generalizing n seen with
  | nil => simpa [values] using (scan_step ok).1
  | cons head pre ih =>
    obtain ⟨_, tail⟩ := (scan_step ok).2
    simpa [values, Nat.add_assoc] using ih tail

/-- Strengthen the claim for induction. The remaining calls must be
distinct both from one another and from the objects seen so far. -/
theorem unique_calls {n : Nat} {seen : List UInt8} {ops : List Op}
    (ok : scan n seen ops = true) :
    (ops.filterMap Op.object).Nodup ∧
    ∀ id ∈ ops.filterMap Op.object, id ∉ seen := by
  induction ops generalizing n seen with
  | nil => simp
  | cons op rest ih =>
    simp only [scan, Bool.and_eq_true] at ok
    have tail := ok.2
    rw [List.filterMap_cons]
    cases h : op.object with
    | none => exact ih (n := n + op.writes) (seen := seen) (by simpa [h] using tail)
    | some id =>
      -- Any later occurrence of this ID would collide with the new head
      -- of seen. The test at this step rules out the earlier occurrences.
      simp [h] at tail
      obtain ⟨distinct, disjoint⟩ := ih tail.2
      refine ⟨List.nodup_cons.mpr ⟨fun mem => disjoint id mem (by simp), distinct⟩, ?_⟩
      intro other mem
      rcases List.mem_cons.mp mem with rfl | later
      · exact tail.1
      · exact fun old => disjoint other later (List.mem_cons_of_mem _ old)

/-- The peak of each table bounds that table at every call site. -/
theorem le_peak (size : Op → Nat) {op : Op} {ops : List Op} (mem : op ∈ ops) :
    size op ≤ peak size ops := by
  induction ops with
  | nil => simp at mem
  | cons head rest ih =>
    rw [peak]
    rcases List.mem_cons.mp mem with rfl | later
    · exact Nat.le_max_left _ _
    · exact Nat.le_trans (ih later) (Nat.le_max_right _ _)

/-- State the bounds in terms of the decoded operations and the host
tables. Output range [start, end) is empty for a sink. -/
structure Safe (ops : List Op) (taps : List UInt8) (r : Resources) : Prop where
  exactCounts : r = resources ops taps
  busLimit : r.values ≤ 256
  validTaps : ∀ i ∈ taps, i.toNat < r.values
  uniqueCalls : (ops.filterMap Op.object).Nodup
  access : ∀ pre op rest, ops = pre ++ op :: rest →
    (∀ i ∈ op.reads, i.toNat < values pre) ∧
    values pre + op.writes ≤ r.values
  tables : ∀ id args count, Op.call id args count ∈ ops →
    id.toNat < r.objects ∧ args.length ≤ r.maxInputs ∧ count.toNat ≤ r.maxOutputs

/-- Every accepted wire image has a decoded schedule with safe accesses.
The host must still supply the tables and check native port signatures. -/
theorem verify_sound {code taps : List UInt8} {r : Resources}
    (accepted : verify code taps = some r) :
    ∃ ops, decode code = some ops ∧ Safe ops taps r := by
  -- Recover the schedule that produced this report. Only a complete
  -- decoding followed by all three successful checks returns a value.
  unfold verify at accepted
  obtain ⟨ops, decoded, ok⟩ := Option.bind_eq_some_iff.mp accepted
  simp only [Bool.and_eq_true, decide_eq_true_eq, List.all_eq_true] at ok
  split at ok
  · rename_i passed
    cases ok
    obtain ⟨⟨checked, bound⟩, outputs⟩ := passed
    refine ⟨ops, decoded, rfl, bound, outputs, (unique_calls checked).1, ?_, ?_⟩

    -- The remaining suffix contributes a nonnegative number of results.
    -- Even the last write therefore fits the table sized by the report.
    · intro pre op rest eq
      subst ops
      refine ⟨by simpa using read_after_write pre op rest checked, ?_⟩
      change values pre + op.writes ≤ values (pre ++ op :: rest)
      rw [values_append, values]
      omega

    -- The slot extent is one greater than the highest used ID. Each
    -- port count is a length and can equal its own maximum.
    · intro id args count mem
      exact ⟨le_peak Op.slots mem, le_peak Op.inputsNeeded mem, le_peak Op.outputsNeeded mem⟩
  · contradiction

end WaveGraph

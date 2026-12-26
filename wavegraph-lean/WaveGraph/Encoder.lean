import WaveGraph.Bytecode

/-!
# Between a schedule and its v1 bytes

CALL has room for zero to 255 inputs. Their count comes before the
output count and the ordered list of source buses.
That byte is also how the decoder finds the next opcode. A wrapped
length would silently move the instruction boundary.

Follow `Op::encode` in `wavegraph-core/src/bytecode.rs`, using a list
of bytes so there is no fixed buffer to exhaust. The two round trips
preserve wire syntax. Bus availability and object uniqueness are
separate requirements checked by `verify`.
-/

namespace WaveGraph

/-- Every operand already fits a byte except the length of a CALL's
input list. Reject a count of 256 before narrowing it to zero. -/
def encodeOps : List Op → Option (List UInt8)
  | [] => some []
  | .call id args outputs :: rest =>
    if args.length < 256 then
      (encodeOps rest).map fun tail =>
        1 :: id :: UInt8.ofNat args.length :: outputs :: (args ++ tail)
    else none
  | .gain bus level :: rest => (encodeOps rest).map (2 :: bus :: level :: ·)
  | .mix a b :: rest => (encodeOps rest).map (3 :: a :: b :: ·)

/-- Write the version once. A failure anywhere rejects the whole program. -/
def encode (ops : List Op) : Option (List UInt8) :=
  (encodeOps ops).map (1 :: ·)

/-- A schedule fits the wire format exactly when every CALL's inlet
count fits a byte. GAIN and MIX have fixed lengths and need no count. -/
theorem encode_iff (ops : List Op) :
    (∃ code, encode ops = some code) ↔ ∀ op ∈ ops, op.inputsNeeded < 256 := by
  -- Prepending a header preserves success unless its count overflows.
  have fits (xs : List Op) :
      (encodeOps xs).isSome = true ↔ ∀ op ∈ xs, op.inputsNeeded < 256 := by
    induction xs with
    | nil => simp [encodeOps]
    | cons op rest ih =>
      cases op with
      | call id args outputs =>
        rw [encodeOps]
        split <;> rename_i h <;> simp [ih, Op.inputsNeeded, h]
      | gain | mix => simp [encodeOps, ih, Op.inputsNeeded]

  -- The version itself always fits.
  rw [← Option.isSome_iff_exists, encode, Option.isSome_map, fits]

/-- Decoding a successful encoding recovers each operand in port order. -/
theorem decodeOps_encodeOps {ops : List Op} {bytes : List UInt8}
    (ok : encodeOps ops = some bytes) : decodeOps bytes = some ops := by
  induction ops generalizing bytes with
  | nil =>
    cases ok
    exact decodeOps.eq_1
  | cons op rest ih =>
    cases op with
    | call id args outputs =>
      -- The count fits, so take and drop split the concatenation
      -- exactly between the final inlet and the following opcode.
      rw [encodeOps] at ok
      split at ok
      · rename_i fits
        obtain ⟨tail, written, rfl⟩ := Option.map_eq_some_iff.mp ok
        have count : (UInt8.ofNat args.length).toNat = args.length := by
          exact Nat.mod_eq_of_lt fits
        rw [decodeOps, count, ite_eq_left (by simp), List.take_left, List.drop_left, ih written]
        rfl
      · contradiction
    | gain bus level | mix bus level =>
      -- Both arithmetic forms leave a suffix after exactly three bytes.
      rw [encodeOps] at ok
      obtain ⟨tail, written, rfl⟩ := Option.map_eq_some_iff.mp ok
      rw [decodeOps, ih written]
      rfl

/-- The version byte and the instruction stream round-trip together. -/
theorem decode_encode {ops : List Op} {code : List UInt8}
    (ok : encode ops = some code) : decode code = some ops := by
  obtain ⟨bytes, written, rfl⟩ := Option.map_eq_some_iff.mp ok
  exact decodeOps_encodeOps written

/-- Every accepted stream has a unique encoding. Follow the decoder's
recursion so the induction hypothesis starts at the next opcode. -/
theorem encodeOps_decodeOps {bytes : List UInt8} {ops : List Op}
    (ok : decodeOps bytes = some ops) : encodeOps ops = some bytes := by
  induction bytes using decodeOps.induct generalizing ops with
  | case1 =>
    rw [decodeOps] at ok
    cases ok
    rfl
  | case2 id n outputs rest enough ih =>
    -- The decoder checked that all n inlets exist. Re-encoding this
    -- prefix therefore emits exactly the original count and payload.
    rw [decodeOps, ite_eq_left enough] at ok
    obtain ⟨tail, read, rfl⟩ := Option.map_eq_some_iff.mp ok
    rw [encodeOps, List.length_take_of_le enough, ite_eq_left n.toNat_lt,
        UInt8.ofNat_toNat, ih read, Option.map_some, List.take_append_drop]
  | case4 a b rest ih | case5 a b rest ih =>
    rw [decodeOps] at ok
    obtain ⟨tail, read, rfl⟩ := Option.map_eq_some_iff.mp ok
    rw [encodeOps, ih read]
    rfl
  -- Neither a truncated CALL nor a malformed header can decode.
  | case3 id n outputs rest short =>
    rw [decodeOps, ite_eq_right short] at ok
    contradiction
  | case6 bytes h₀ h₁ h₂ h₃ =>
    rw [decodeOps.eq_5 bytes h₀ h₁ h₂ h₃] at ok
    contradiction

/-- A successful v1 decode determines every byte, including the version. -/
theorem encode_decode {code : List UInt8} {ops : List Op}
    (ok : decode code = some ops) : encode ops = some code := by
  unfold decode at ok
  split at ok
  · rw [encode, encodeOps_decodeOps ok]
    rfl
  · contradiction

-- A count of 255 fills the field and leaves bus 255 addressable.
example : encode [.call 0 (List.replicate 255 255) 0] =
    some ([1, 1, 0, 255, 0] ++ List.replicate 255 255) := by
  simp only [encode, encodeOps, List.length_replicate, ite_eq_left (by decide : 255 < 256),
    Option.map_some, List.append_nil]
  rfl

-- A count of 256 does not fit. A valid prefix cannot hide the error.
example : encode [.call 0 [] 1, .call 1 (List.replicate 256 0) 1] = none := by
  simp only [encode, encodeOps, List.length_replicate]
  rfl

end WaveGraph

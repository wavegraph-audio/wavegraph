# Each pair covers consecutive frames on the same stack. Stackgauge
# stops at the first component's leaf prologue. The second component
# starts at its callee, so the two measurements share no frame.
if length != 2 or (map([.elf, .bottom_address, .top_address, .budget_bytes]) | unique | length) != 1
   or any(.[]; .status != "within-route" or .stack_bottom != "__sstack_bottom"
          or .stack_top != "__sstack_top" or (.peak_bytes | type) != "number") then
  error("Expected two successful routes on the same supervisor stack")
else
  # Keep 4 KiB for SOFT0 dispatch, callees below the measured prologues,
  # and nested interrupts. This is a regression margin, not a worst case.
  4096 as $reserve |
  .[0].budget_bytes as $budget |
  (map(.peak_bytes) | add) as $used |
  "\($name) uses \($used) of \($budget) bytes with \($reserve) bytes required free." as $summary |
  if $used + $reserve > $budget then error($summary) else $summary end
end

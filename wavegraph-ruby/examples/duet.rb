# frozen_string_literal: true

require "wavegraph"

# Give the engine up to four bounded reads to apply the edit. An idle
# interval is a valid reply. Never resend an edit while waiting for it.
def wait_for_cutoff(subscription, hz)
  4.times do
    state = subscription.wait_for_change(timeout_ms: 1_000)
    return state if state && state.effective == hz
  end
  raise "Expected #{hz} Hz, last saw #{subscription.current.effective} Hz"
end

def play_note(rack)
  rack.note_on(38, channel: 1)
  sleep 0.4
  rack.note_off(38, channel: 1)
  sleep 0.2
end

def show_filters(left, right)
  puts "Left #{left.effective} Hz (#{left.owner})  Right #{right.effective} Hz (#{right.owner})"
end

headless = ARGV == ["--headless"]
abort "Usage: ruby duet.rb [--headless]" unless ARGV.empty? || headless
patch = File.binread(File.join(__dir__, "duet.wg"))

WaveGraph.open(patch, headless: headless) do |rack|
  rack.stop
  graph = rack.graph
  left = graph.instrument("tb303.1")[:cutoff]
  right = graph.instrument("tb303.2")
  cutoff = right[:cutoff]

  # Ask the instrument what this MIDI message would do, without sending it.
  hz = right.explain_cc(74, 64).fetch(:cutoff)
  puts "CC74 at 64 maps to #{hz} Hz. The right filter is still at #{cutoff.get.effective} Hz."
  play_note(rack) unless headless

  # Take the snapshot before submitting the edit. The new value might
  # already be sounding by the time Ruby makes its first Wait request.
  changes = cutoff.subscribe
  cutoff.set(315.125)
  state = wait_for_cutoff(changes, 315.125)
  show_filters(left.get, state)
  play_note(rack) unless headless

  # A channel CC reaches both voices. The left filter starts at 721 Hz,
  # so its owner can change even though its frequency stays the same.
  rack.cc(74, 64, channel: 1)
  state = wait_for_cutoff(changes, hz)
  show_filters(left.get, state)
  play_note(rack) unless headless
end

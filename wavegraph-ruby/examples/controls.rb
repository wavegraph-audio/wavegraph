# frozen_string_literal: true

require "wavegraph"

# Inspect the factory rack without opening an audio device, or pass the
# Unix socket path of a running host to inspect its patch instead.
def list_controls(rack)
  rack.instruments.each do |instrument|
    node = instrument.node
    puts "#{instrument.id} (#{node.alias})"
    instrument.controls.each do |control|
      domain = if control.choices.empty?
                 format("%g..%g %s", control.min, control.max, control.unit).rstrip
               else
                 control.choices.join(", ")
               end
      puts "  #{control.key}  #{control.label}  #{domain}"
    end
  end
end

case ARGV.size
when 0
  WaveGraph.open(headless: true) { |rack| list_controls(rack) }
when 1
  WaveGraph::Remote.connect(ARGV.first) { |rack| list_controls(rack) }
else
  abort "Usage: ruby controls.rb [SOCKET]"
end

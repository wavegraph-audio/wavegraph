# frozen_string_literal: true

require_relative "wavegraph/version"

# Embed the WaveGraph audio engine in a Ruby process.
module WaveGraph
  class Error < StandardError; end
  class InvalidPatch < Error; end
  class ClosedError < Error; end
  # The host reassigned a node. Discover the graph again before editing.
  class StaleTarget < Error; end
  # An exchange ran out of time. A timed-out edit may have been applied.
  class TimeoutError < Error; end
  class BusyError < Error; end
  class Unsupported < Error; end

  # :call-seq:
  #   WaveGraph.open(source = nil, bpm: 122, headless: false) { |host| ... } -> object
  #
  # Play the factory 3389 rack, a string of .wg source, or a compiled
  # WaveGraph::Patch. Yields a WaveGraph::Host and returns the block's value.
  # The host shuts down even if the block raises. Set +headless+ to +true+
  # to run the patch without opening an audio device.
  def self.open(...)
    Host.open(...)
  end

  # Compile UTF-8 .wg source into a WaveGraph::Patch for reuse across hosts.
  # Call WaveGraph::Patch#close when finished with the patch. Invalid source
  # raises WaveGraph::InvalidPatch with the compiler's diagnostic.
  def self.compile(source)
    Patch.compile(source)
  end
end

require_relative "wavegraph/native"
require_relative "wavegraph/native_remote"
require_relative "wavegraph/patch"
require_relative "wavegraph/performance"
require_relative "wavegraph/parameter"
require_relative "wavegraph/graph"
require_relative "wavegraph/remote"
require_relative "wavegraph/host"

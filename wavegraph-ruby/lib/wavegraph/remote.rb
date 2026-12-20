# frozen_string_literal: true

require "socket"

module WaveGraph
  # Graph discovery and MIDI performance shared by Host and Remote.
  module Controller
    include Performance

    # Read a fresh Remote v2 snapshot. A new host may need to render its
    # first audio block before the graph becomes available.
    def graph
      Graph.new(@client, @client.call(:graph))
    end

    # Return all explicitly bound instruments in the current graph.
    def instruments
      graph.instruments
    end

    # Resolve an explicit instance ID, e.g. "tb303.2". An unknown ID raises
    # KeyError, even if a similarly named node or MIDI channel exists.
    def instrument(id)
      graph.instrument(id)
    end
  end

  # Control a running desktop WaveGraph host over its Unix socket.
  # Disconnecting leaves the engine playing.
  #
  #   WaveGraph::Remote.connect do |rack|
  #     rack.instruments.each { |instrument| puts instrument.id }
  #   end
  class Remote
    include Controller

    # Connect to +path+, or the same per-user socket as the wr command.
    # With a block, close on exit and return the block's result. Without
    # one, the caller owns the connection and must call #close.
    def self.connect(path = nil)
      unless path
        runtime = ENV["XDG_RUNTIME_DIR"]
        path = if runtime&.start_with?("/")
                 File.join(runtime, "wavegraph.sock")
               else
                 File.join(Dir.home, ".wavegraph.sock")
               end
      end
      remote = UNIXSocket.open(path) { |socket| new(socket) }
      return remote unless block_given?

      begin
        yield remote
      ensure
        remote.close
      end
    end

    private_class_method :new

    def initialize(socket)
      @client = Native::Client.new(socket)
    end

    # Disconnect this client and invalidate its parameters and subscriptions.
    def close
      @client.close
    end

    def closed?
      @client.closed?
    end
  end
end

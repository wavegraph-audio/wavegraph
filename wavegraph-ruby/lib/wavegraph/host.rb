# frozen_string_literal: true

require "socket"

module WaveGraph
  # An embedded engine with the same Remote v2 controls as Remote.
  class Host
    include Controller

    # A nil source selects the bundled 3389 rack.
    def self.start(source = nil, bpm: 122, headless: false)
      new(source, bpm, headless)
    end

    def self.open(...)
      raise ArgumentError, "Host.open requires a block" unless block_given?

      host = start(...)
      begin
        yield host
      ensure
        loop { break if host.shutdown }
      end
    end

    private_class_method :new

    # The closure owns only the native slot. Copies of a Host share its
    # mutex, slot, and client. The last owner triggers this fallback.
    def self.reaper(slot, pid)
      proc do
        next if Process.pid != pid || slot.read_pointer.null?
        begin
          Thread.new do
            loop { break unless Native.host_shutdown(slot, 5000) == Native::TIMEOUT }
          end
        rescue ThreadError
          # Ruby is exiting and can no longer start a thread.
        end
      end
    end
    private_class_method :reaper

    def initialize(source, bpm, headless)
      unless bpm.is_a?(Integer) && (30..300).cover?(bpm)
        raise ArgumentError, "bpm must be an Integer between 30 and 300"
      end
      unless headless == true || headless == false
        raise ArgumentError, "headless must be true or false"
      end

      @pid = Process.pid
      @lock = Mutex.new
      @slot = FFI::MemoryPointer.new(:pointer)
      ObjectSpace.define_finalizer(@lock, Host.send(:reaper, @slot, @pid))
      server, peer = UNIXSocket.pair
      begin
        @client = Native::Client.new(peer, keeper: @lock)
        case source
        when nil
          Native.check(Native.host_start(server.fileno, nil, bpm, headless, @slot))
        when Patch
          source.send(:with_pointer) do |pointer|
            Native.check(Native.host_start(server.fileno, pointer, bpm, headless, @slot))
          end
        else
          Native.with_source(source) do |buffer, length|
            Native.check(Native.host_start_source(server.fileno, buffer, length, bpm, headless, @slot))
          end
        end
      ensure
        # Both native owners duplicate their endpoint on success.
        server.close
        peer.close
        @client&.close if @slot.read_pointer.null?
      end
    end

    # Return false on timeout. The caller retains the host and can retry.
    def shutdown(timeout_ms: 5000)
      unless timeout_ms.is_a?(Integer) && (0..0xffff_ffff).cover?(timeout_ms)
        raise ArgumentError, "timeout_ms must be an unsigned 32-bit Integer"
      end
      raise Error, "cannot join a host started before fork" if Process.pid != @pid

      @lock.synchronize do
        status = Native.host_shutdown(@slot, timeout_ms)
        return false if status == Native::TIMEOUT

        @client.close if @slot.read_pointer.null?
        Native.check(status)
        true
      end
    end

    def closed?
      @lock.synchronize { @slot.read_pointer.null? }
    end
  end
end

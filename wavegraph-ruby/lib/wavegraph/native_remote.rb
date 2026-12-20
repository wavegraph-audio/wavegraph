# frozen_string_literal: true

require "json"

module WaveGraph
  module Native
    module Remote
      extend FFI::Library

      bundled = File.join(__dir__, "native", FFI.map_library_name("wavegraph_ruby"))
      ffi_lib ENV.fetch("WAVEGRAPH_REMOTE_LIBRARY") { File.file?(bundled) ? bundled : "wavegraph_ruby" }

      class Binding < FFI::Struct
        layout :session, :uint32, :revision, :uint32, :generation, :uint32, :node, :uint8
      end

      attach_function :open, :wg_remote_open, [:int, :pointer], :pointer
      attach_function :free, :wg_remote_free, [:pointer], :void
      attach_function :free_reply, :wg_reply_free, [:pointer], :void
      attach_function :free_subscription, :wg_subscription_free, [:pointer], :void

      # Release the GVL during every socket exchange, including a pending Wait.
      attach_function :midi, :wg_midi, [:pointer, :uint8, :uint8, :uint8], :pointer, blocking: true
      attach_function :hello, :wg_hello, [:pointer], :pointer, blocking: true
      attach_function :graph, :wg_graph, [:pointer], :pointer, blocking: true
      target = [:pointer, Binding.by_value]
      parameter = target + [:uint16]
      attach_function :describe, :wg_describe, target, :pointer, blocking: true
      attach_function :explain, :wg_explain, target + [:uint8, :uint8], :pointer, blocking: true
      attach_function :get, :wg_get, parameter, :pointer, blocking: true
      attach_function :set, :wg_set, parameter + [:float], :pointer, blocking: true
      attach_function :subscribe, :wg_subscribe, parameter + [:pointer], :pointer, blocking: true
      attach_function :refresh, :wg_refresh, [:pointer, :pointer, :bool, :uint32], :pointer, blocking: true

      ERRORS = { stale: StaleTarget, invalid: ArgumentError, timeout: TimeoutError,
                 unsupported: Unsupported, busy: BusyError }.freeze

      def self.decode(reply)
        return if reply.null?

        result = JSON.parse(reply.read_string, symbolize_names: true, freeze: true)
        if result.is_a?(Hash) && result.key?(:error)
          raise ERRORS.fetch(result[:error].to_sym, Error), result.fetch(:message)
        end
        result
      ensure
        free_reply(reply) unless reply.null?
      end
    end

    # The embedded and standalone interfaces both own one connection.
    # Keep the host's reaper alive as long as any instrument can use it.
    class Client
      def initialize(socket, keeper: nil)
        @keeper = keeper
        @pid = Process.pid
        @reader = Mutex.new
        @midi = Mutex.new
        out = FFI::MemoryPointer.new(:pointer)
        Thread.handle_interrupt(Object => :never) do
          Remote.decode(Remote.open(socket.fileno, out))
          @handle = FFI::AutoPointer.new(out.read_pointer, Remote.method(:free))
        end
      end

      def close
        @reader.synchronize do
          @midi.synchronize do
            Thread.handle_interrupt(Object => :never) { @handle.free if @handle.autorelease? }
          end
        end
        nil
      end

      def closed?
        !@handle.autorelease?
      end

      def call(operation, *args)
        lock = operation == :midi ? @midi : @reader
        lock.synchronize do
          raise ClosedError, "connection is closed" if closed?
          raise Error, "cannot use a connection opened before fork" if Process.pid != @pid

          # Each reply belongs to Ruby until decode releases it. Native I/O
          # has a deadline, so an interrupt cannot leave a half-read reply.
          Thread.handle_interrupt(Object => :never) do
            Remote.decode(Remote.public_send(operation, @handle, *args))
          end
        end
      end

      def long_poll?
        @long_poll = call(:hello) unless defined?(@long_poll)
        @long_poll
      end

      def subscribe(binding, id)
        out = FFI::MemoryPointer.new(:pointer)
        Thread.handle_interrupt(Object => :never) do
          initial = call(:subscribe, binding, id, out)
          cursor = FFI::AutoPointer.new(out.read_pointer, Remote.method(:free_subscription))
          [cursor, initial]
        end
      end
    end
  end
end

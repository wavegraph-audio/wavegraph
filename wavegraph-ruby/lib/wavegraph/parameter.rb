# frozen_string_literal: true

module WaveGraph
  # A snapshot of an applied audio block. The program supplies +base+.
  # The voice hears +effective+. The owner is :program, :manual, or :clip.
  # An owner change alone can matter even when the dial stays still.
  Observation = Struct.new(:frame, :base, :effective, :owner, keyword_init: true) do
    def initialize(**attributes)
      super(**attributes, owner: attributes.fetch(:owner).to_sym)
      freeze
    end
  end

  # A native control on one captured instrument binding. The descriptor
  # comes from the instrument, including its units, choices, and CC mapping.
  #
  #   cutoff = rack.instrument("tb303.2")[:cutoff]
  #   changes = cutoff.subscribe
  #   cutoff.set(315.125)
  #   p changes.wait_for_change
  class Parameter
    attr_reader :key, :id, :label, :unit, :min, :max, :choices, :ccs

    def initialize(client, binding, descriptor) # :nodoc:
      @client = client
      @binding = binding
      @descriptor = descriptor
      @key = descriptor.fetch(:key).to_sym
      @id = descriptor.fetch(:id)
      @label = descriptor.fetch(:label)
      @unit = descriptor.fetch(:unit)
      @min = descriptor.fetch(:min)
      @max = descriptor.fetch(:max)
      @choices = descriptor.fetch(:choices)
      @ccs = descriptor.fetch(:ccs)
      freeze
    end

    def readable?
      @descriptor.fetch(:readable)
    end

    def writable?
      @descriptor.fetch(:writable)
    end

    def watchable?
      @descriptor.fetch(:watchable)
    end

    def integer?
      @descriptor.fetch(:integer)
    end

    # Read applied state without taking ownership away from a clip.
    def get
      raise Unsupported, "#{key} is not readable" unless readable?

      Observation.new(**@client.call(:get, @binding, id))
    end

    # Queue a native value, or the name of a choice such as "square".
    # Returns :queued. The edit can still be pending when #get runs.
    # After a timeout, check applied state before deciding on another edit.
    def set(value)
      raise Unsupported, "#{key} is not writable" unless writable?

      value = choices.index(value) if value.is_a?(String)

      # The instrument advertises and consumes binary32. Compare in that
      # domain so a Ruby Float such as 0.05 reaches a 0.05f32 endpoint.
      # Check integrality first so rounding cannot hide a fraction.
      if value.is_a?(Numeric) && value.real? && value.finite? && (!integer? || value == value.to_i)
        native = [value.to_f].pack("f").unpack1("f")
      end
      unless native&.between?(min, max)
        domain = choices.empty? ? "#{min}..#{max} #{unit}".strip : choices.join(", ")
        raise ArgumentError, "#{key} expects #{domain}"
      end

      @client.call(:set, @binding, id, native)
      :queued
    end

    # Capture the current observation before sending an edit that may
    # change it. The server keeps no list of subscribers.
    def subscribe
      raise Unsupported, "#{key} cannot be watched" unless readable? && watchable?

      Subscription.new(@client, @binding, id)
    end

    # Yield one snapshot and subsequent changes until the block breaks.
    # Without a block, return an Enumerator. An explicit +interval_ms+
    # selects periodic polling. Quiet intervals never produce a duplicate.
    def watch(interval_ms: nil)
      unless interval_ms.nil? || (interval_ms.is_a?(Integer) && interval_ms.positive?)
        raise ArgumentError, "interval_ms must be a positive integer"
      end
      return enum_for(__method__, interval_ms: interval_ms) unless block_given?

      subscription = subscribe
      yield subscription.current
      loop do
        state = if interval_ms
                  sleep(interval_ms / 1000.0)
                  subscription.poll
                else
                  subscription.wait_for_change
                end
        yield state if state
      end
    end
  end

  # The last observation of one binding. Drop it to stop watching.
  # The host can coalesce intermediate states between reads. Use this
  # for controller feedback, not recording every gesture.
  class Subscription
    attr_reader :current

    def initialize(client, binding, id) # :nodoc:
      @client = client
      @lock = Mutex.new
      @long_poll = client.long_poll?
      @cursor, initial = client.subscribe(binding, id)
      @current = Observation.new(**initial)
    end

    # Check immediately for a new block. Identical state advances the
    # frame in #current but returns nil.
    def poll
      refresh(false, 2000)
    end

    # Wait for a change to base, effective value, or owner. The host can
    # hold a request for half the I/O budget, up to 500 ms. An idle reply
    # returns nil. An I/O timeout raises TimeoutError and preserves the
    # observation. Earlier v2 hosts use a short poll after up to 50 ms.
    def wait_for_change(timeout_ms: 1000)
      unless timeout_ms.is_a?(Integer) && (2..0xffff_ffff).cover?(timeout_ms)
        raise ArgumentError, "timeout_ms must be an integer in 2..4294967295"
      end

      return refresh(true, timeout_ms) if @long_poll

      delay = [timeout_ms / 2, 50].min
      sleep(delay / 1000.0)
      refresh(false, timeout_ms - delay)
    end

    private

    def initialize_copy(_other)
      raise TypeError, "subscribe again to create a separate cursor"
    end

    def refresh(wait, timeout_ms)
      @lock.synchronize do
        Thread.handle_interrupt(Object => :never) do
          changed, state = @client.call(:refresh, @cursor, wait, timeout_ms)
          @current = Observation.new(**state)
          @current if changed
        end
      end
    end
  end
end

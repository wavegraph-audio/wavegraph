# frozen_string_literal: true

module WaveGraph
  # Performance commands use MIDI on the host's WaveGraph Remote socket.
  module Performance
    # Start the sequencer at step one.
    def play
      write_midi(0xfa)
    end

    # Stop the sequencer. Live MIDI and the audio engine stay available.
    def stop
      write_midi(0xfc)
    end

    def note_on(note, velocity: 100, channel: 1)
      write_midi(0x90 | channel_index(channel),
                 midi_value(:note, note), midi_value(:velocity, velocity, 1..127))
    end

    def note_off(note, channel: 1)
      write_midi(0x80 | channel_index(channel), midi_value(:note, note), 64)
    end

    def cc(controller, value, channel: 1)
      write_midi(0xb0 | channel_index(channel),
                 midi_value(:controller, controller), midi_value(:value, value))
    end

    private

    def channel_index(channel)
      midi_value(:channel, channel, 1..16) - 1
    end

    def midi_value(name, value, range = 0..127)
      return value if value.is_a?(Integer) && range.cover?(value)

      raise ArgumentError, "#{name} must be an integer in #{range}"
    end

    def write_midi(status, key = 0, value = 0)
      @client.call(:midi, status, key, value)
      self
    end
  end
end

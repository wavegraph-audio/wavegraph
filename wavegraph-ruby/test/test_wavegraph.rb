# frozen_string_literal: true

require "minitest/autorun"
require "socket"
require "timeout"
require "tmpdir"
require "wavegraph"

class WaveGraphTest < Minitest::Test
  SOURCE = <<~WG
    node bass tb303 ch=1
    output left bass.out
    output right bass.out
  WG

  DUET = <<~WG
    patch Rack
    node acid tb303 instance=tb303.1 ch=1 cutoff=721
    outlet bus acid.out
    end
    node rack Rack
    node tb303_1 tb303 instance=tb303.2 ch=1 cutoff=707
    output left rack.bus
    output right tb303_1.out
  WG

  def test_host_owns_its_compiled_patch
    patch = WaveGraph.compile(SOURCE)
    2.times do |i|
      WaveGraph.open(patch, headless: true) do |host|
        patch.close if i == 1
        host.stop
        host.note_on(36, channel: 1)
        host.note_off(36, channel: 1)
        assert_equal ["bass"], host.graph.nodes.map(&:alias)
      end
    end
    assert_raises(WaveGraph::ClosedError) { WaveGraph::Host.start(patch, headless: true) }
  ensure
    patch&.close
  end

  def test_open_closes_the_host_and_propagates_the_block_exception
    host = cutoff = nil
    error = assert_raises(RuntimeError) do
      WaveGraph.open(DUET, bpm: 130, headless: true) do |rack|
        host = rack
        cutoff = rack.instrument("tb303.1")[:cutoff]
        raise "end performance"
      end
    end
    assert_equal "end performance", error.message
    assert_predicate host, :closed?
    assert_raises(WaveGraph::ClosedError) { cutoff.get }
    assert_raises(WaveGraph::ClosedError) { host.play }
  end

  def test_poll_and_join
    host = WaveGraph::Host.start(headless: true)
    complete = host.shutdown(timeout_ms: 0)
    assert_includes [true, false], complete
    refute_predicate host, :closed? unless complete
    assert host.shutdown(timeout_ms: 5_000)
    assert_predicate host, :closed?
  ensure
    host&.shutdown
  end

  def test_compile_and_start_report_diagnostics
    [-> { WaveGraph.compile("?") }, -> { WaveGraph::Host.start("?", headless: true) }].each do |call|
      error = assert_raises(WaveGraph::InvalidPatch, &call)
      assert_match(/line 1/i, error.message)
    end
  end

  def test_factory_graph_and_linked_controls
    WaveGraph.open(headless: true) do |rack|
      assert_equal %w[tb303.1 tb303.2 tr808.1 tr909.1], rack.instruments.map(&:id).sort
      kit = rack.instrument("tr909.1")
      assert_equal ["drums909", 4, 4], [kit.node.alias, kit.node.channel, kit.node.track]
      kick = kit.node.outlets.find { |port| port.name == "kick" }
      assert_equal :signal, kick.kind
      cables = rack.graph.connections.map { |c| [c.source, c.destination] }
      assert_includes cables, ["tr909.1.kick", "strip1.key"]

      before = kit[:kick_decay].get
      assert_equal({ kick_decay: 50, snare_decay: 50, clap_decay: 50 }, kit.explain_cc(75, 64))
      assert_equal before.effective, kit[:kick_decay].get.effective
      assert_raises(ArgumentError) { kit[:kick_decay].set(50.5) }
    end
  end

  def test_parameter_discovery_and_validation
    WaveGraph.open(DUET, headless: true) do |rack|
      first = rack.instrument("tb303.1")
      assert_equal "rack.acid", first.node.alias
      assert_equal "tb303_1", rack.instrument("tb303.2").node.alias
      assert_raises(KeyError) { rack.instrument("tb303_1") }
      assert_raises(KeyError) { rack.instrument("tb303.3") }
      assert_includes first.controls.map(&:key), :cutoff
      assert_equal %w[saw square], first[:waveform].choices
      cutoff = first["cutoff"]
      assert_equal ["CUTOFF", "Hz", 62, 8000, [74]],
                   [cutoff.label, cutoff.unit, cutoff.min, cutoff.max, cutoff.ccs]
      assert_predicate cutoff, :readable?
      assert_predicate cutoff, :writable?
      assert_predicate cutoff, :watchable?
      assert_raises(ArgumentError) { cutoff.set(8001) }
      assert_raises(ArgumentError) { cutoff.set(Float::NAN) }
      assert_raises(ArgumentError) { first.explain_cc(74, 128) }
      assert_raises(ArgumentError) { first[:waveform].set("triangle") }
      assert_raises(ArgumentError) { cutoff.watch(interval_ms: false) }
      assert_equal :queued, first[:waveform].set("square")
      assert_equal :queued, first[:decay].set(0.05)
      assert_equal :queued, first[:attack].set(0.06)
    end
  end

  def test_instance_edit_then_channel_broadcast
    WaveGraph.open(DUET, headless: true) do |rack|
      left = rack.instrument("tb303.1")[:cutoff].subscribe
      right = rack.instrument("tb303.2")
      cutoff = right[:cutoff]
      sub = cutoff.subscribe
      assert_equal 707, sub.current.effective
      assert_equal({ cutoff: 721 }, right.explain_cc(74, 64))

      # Submission precedes rendering. Wait from the pre-edit observation.
      frame = sub.current.frame
      assert_equal :queued, cutoff.set(315.125)
      changed = next_change(sub)
      assert_operator changed.frame, :>, frame
      assert_equal [315.125, 315.125], [changed.base, changed.effective]
      assert_nil left.poll

      # The left filter is already at 721 Hz. Only its owner should change.
      assert_equal [721, :program], [left.current.effective, left.current.owner]
      rack.cc(74, 64, channel: 1)
      state = next_change(left)
      assert_equal [721, 721, :manual], [state.base, state.effective, state.owner]
      assert_equal 721, next_change(sub).effective
    end
  end

  def test_idle_wait_and_poll
    WaveGraph.open(DUET, headless: true) do |rack|
      sub = rack.instrument("tb303.1")[:cutoff].subscribe
      frame = sub.current.frame
      assert_nil sub.wait_for_change(timeout_ms: 200)
      assert_equal frame, sub.current.frame
      Timeout.timeout(5) do
        loop do
          assert_nil sub.poll
          break if sub.current.frame > frame

          sleep 0.005
        end
      end
    end
  end

  def test_watch_yields_a_snapshot_then_changes_and_releases_the_client_between_yields
    WaveGraph.open(DUET, headless: true) do |rack|
      cutoff = rack.instrument("tb303.2")[:cutoff]
      assert_kind_of Enumerator, cutoff.watch
      assert_equal [707], cutoff.watch.take(1).map(&:effective)

      values = []
      Timeout.timeout(5) do
        cutoff.watch(interval_ms: 10) do |state|
          values << state.effective
          break if values.size == 2

          cutoff.set(808)
        end
      end
      assert_equal [707, 808], values
      assert_equal 808, cutoff.get.effective
    end
  end

  def test_pending_wait_allows_midi_and_preserves_the_cursor_on_timeout
    with_subscription do |peer, remote, sub|
      previous = sub.current
      wait = Thread.new { sub.wait_for_change }
      request = read_frame(peer)
      assert_equal 39, request.getbyte(5) # Wait
      # Hold the response until Note Off arrives. A single lock around the
      # entire socket exchange would block the note behind the pending Wait.
      remote.note_off(36)
      assert_equal [0x80, 36, 64], read_frame(peer).bytes
      reply(peer, request, 76) # Unchanged
      assert_nil wait.value
      assert_equal previous, sub.current

      assert_raises(WaveGraph::TimeoutError) { sub.wait_for_change(timeout_ms: 40) }
      assert_equal previous, sub.current
      late = read_frame(peer)
      # A late reply to the lost read must not satisfy the next one.
      reply(peer, late, 76)
      stale = Thread.new { reply(peer, read_frame(peer), 77, 4) } # Error::Stale
      assert_raises(WaveGraph::StaleTarget) { sub.wait_for_change }
      stale.value
      assert_equal previous, sub.current
    end
  end

  def test_earlier_v2_host_uses_short_watch
    with_subscription(long_poll: false) do |peer, _, sub|
      wait = Thread.new { sub.wait_for_change }
      request = read_frame(peer)
      assert_equal 37, request.getbyte(5) # Watch
      reply(peer, request, 76)
      assert_nil wait.value
    end
  end

  def test_remote_connect_closes_only_the_client
    # Use the installed engine behind a real listening socket, without a
    # separate installation of the wavegraph command.
    native = WaveGraph.const_get(:Native)
    slot = FFI::MemoryPointer.new(:pointer)
    # Keep the socket path under the macOS sockaddr_un limit on CI.
    Dir.mktmpdir("wg", "/tmp") do |dir|
      path = File.join(dir, "rack.sock")
      server = UNIXServer.new(path)
      begin
        worker = Thread.new do
          peer = server.accept
          native.check(native.host_start(peer.fileno, nil, 122, true, slot))
        ensure
          peer&.close
        end
        remote = WaveGraph::Remote.connect(path) do |client|
          worker.value
          assert_equal 315, client.instrument("tb303.1")[:cutoff].get.effective
          client
        end
        assert_predicate remote, :closed?
        assert_raises(WaveGraph::ClosedError) { remote.stop }
      ensure
        server.close
        worker&.join
        native.check(native.host_shutdown(slot, 5000))
      end
    end
  end

  def test_midi_helpers_write_complete_length_prefixed_frames
    with_peer do |peer, performer|
      performer.play
      performer.note_on(36, channel: 16, velocity: 127)
      performer.cc(74, 80)
      performer.note_off(36, channel: 16)
      performer.stop

      assert_raises(ArgumentError) { performer.note_on(36, velocity: 0) }
      assert_raises(ArgumentError) { performer.cc(128, 0) }
      assert_raises(ArgumentError) { performer.note_off(36, channel: 0) }
      performer.close
      assert_equal [1, 0xfa, 3, 0x9f, 36, 127, 3, 0xb0, 74, 80, 3, 0x8f, 36, 64, 1, 0xfc],
                   peer.read.bytes
    end
  end

  private

  def read_frame(peer)
    peer.read(peer.readbyte)
  end

  # Echo the request ID. These test replies have either an empty payload
  # or a single seven-bit value with a zero high-bit mask.
  def reply(peer, request, tag, value = nil)
    frame = request.bytes.first(11)
    frame[5] = tag
    frame.push(0, value) if value
    frame << 0xf7
    peer.write([frame.size, *frame].pack("C*"))
  end

  # Relay discovery and the initial Get to the real engine. After that
  # we can pause, drop, or reject reads without changing the renderer.
  def with_subscription(long_poll: true)
    with_peer do |peer, remote|
      native = WaveGraph.const_get(:Native)
      slot = FFI::MemoryPointer.new(:pointer)
      UNIXSocket.pair do |engine, relay|
        native.check(native.host_start(engine.fileno, nil, 122, true, slot))
        engine.close
        responses = Thread.new { IO.copy_stream(relay, peer) }
        subscriber = Thread.new { remote.instrument("tb303.1")[:cutoff].subscribe }
        loop do
          frame = read_frame(peer)
          tag = frame.getbyte(5)
          if tag == 32 && !long_poll
            reply(peer, frame, 64, 7) # Hello with Read, Write, and Watch
          else
            relay.write([frame.bytesize].pack("C") + frame)
          end
          break if tag == 35 # Get
        end
        sub = subscriber.value
        native.check(native.host_shutdown(slot, 5000))
        responses.value
        yield peer, remote, sub
      ensure
        native.check(native.host_shutdown(slot, 5000)) unless slot.read_pointer.null?
      end
    end
  end

  # Hand the client one end of a real Unix stream and inspect exactly
  # what reaches the other end without opening a listener.
  def with_peer
    Timeout.timeout(5) do
      UNIXSocket.pair do |socket, peer|
        remote = WaveGraph::Remote.send(:new, socket)
        socket.close
        yield peer, remote
      ensure
        remote&.close
      end
    end
  end

  def next_change(subscription)
    Timeout.timeout(5) do
      loop do
        state = subscription.wait_for_change
        return state if state
      end
    end
  end
end

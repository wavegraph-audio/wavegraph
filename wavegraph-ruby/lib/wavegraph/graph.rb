# frozen_string_literal: true

module WaveGraph
  # A single accepted graph revision. Nodes and cables are immutable.
  # Instruments obtained here keep this exact assignment for later edits.
  class Graph
    # A port in process order. Its kind is :signal or :message.
    Port = Struct.new(:name, :kind, keyword_init: true)

    # A processor, including its scoped alias, optional dotted instance
    # ID, one-based MIDI channel and track, and ordered signal/message ports.
    Node = Struct.new(:id, :generation, :alias, :kind, :instance, :track, :channel,
                      :definition, :inlets, :outlets, keyword_init: true)

    # A signal cable with endpoints formatted as in wr graph.
    Connection = Struct.new(:source, :destination, keyword_init: true)

    attr_reader :session, :revision, :first_frame, :nodes, :connections, :outputs, :instruments

    def initialize(client, data) # :nodoc:
      @session = data.fetch(:session)
      @revision = data.fetch(:revision)
      @first_frame = data.fetch(:first_frame)
      @outputs = data.fetch(:outputs)
      @nodes = data.fetch(:nodes).map do |node|
        Node.new(**node, inlets: ports(node[:inlets]), outlets: ports(node[:outlets])).freeze
      end.freeze
      @connections = data.fetch(:connections).map { |c| Connection.new(**c).freeze }.freeze
      @instruments = @nodes.filter_map do |node|
        next unless node.instance

        binding = Native::Remote::Binding.new
        binding[:session] = session
        binding[:revision] = revision
        binding[:generation] = node.generation
        binding[:node] = node.id
        Instrument.new(client, binding, node)
      end.freeze
      freeze
    end

    # Find one binding in this snapshot without making another request.
    def instrument(id)
      @instruments.find { |instrument| instrument.id == id } ||
        raise(KeyError, "unknown WaveGraph instrument #{id.inspect}")
    end

    private

    def ports(entries)
      entries.map { |p| Port.new(name: p[:name], kind: p.fetch(:kind).to_sym).freeze }.freeze
    end
  end

  # An instrument binding captured by Graph. A replacement in the same slot
  # never inherits an edit. Resolve a new instrument after StaleTarget.
  class Instrument
    attr_reader :node

    def initialize(client, binding, node) # :nodoc:
      @client = client
      @binding = binding
      @node = node
    end

    # Stable dotted ID such as "tb303.1", independent of the patch alias.
    def id
      node.instance
    end

    # Native parameter descriptors bound to this instrument.
    def controls
      @controls ||= @client.call(:describe, @binding).map do |descriptor|
        Parameter.new(@client, @binding, descriptor)
      end.freeze
    end

    # Look up a native control by string or symbol, e.g. bass[:env_mod].
    def [](key)
      controls.find { |parameter| parameter.key.to_s == key.to_s } ||
        raise(KeyError, "unknown parameter #{key.inspect} on #{id}")
    end

    # Preview the destination's mapping without transmitting a CC. A
    # single knob can affect several parameters, so return a Hash keyed
    # by each affected parameter's symbol.
    def explain_cc(controller, value)
      unless [controller, value].all? { |v| v.is_a?(Integer) && (0..127).cover?(v) }
        raise ArgumentError, "controller and value must be integers in 0..127"
      end

      keys = controls.to_h { |control| [control.id, control.key] }
      @client.call(:explain, @binding, controller, value).to_h do |id, native|
        [keys.fetch(id), native]
      end
    end
  end
end

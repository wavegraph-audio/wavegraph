# frozen_string_literal: true

require_relative "lib/wavegraph/version"

Gem::Specification.new do |spec|
  spec.name = "wavegraph"
  spec.version = WaveGraph::VERSION
  spec.authors = ["WaveGraph Developers"]
  spec.summary = "Embed the WaveGraph audio engine or control a running rack from Ruby"
  spec.description = <<~TEXT
    Run WaveGraph synths, drum machines, and effects inside your Ruby
    process or connect to a desktop host with Remote v2. Play the factory
    3389 rack or wire up your own instruments in a .wg patch.

    Send MIDI notes, discover instrument controls, set one filter in Hz,
    and follow automation on the engine's audio sample clock. Platform
    gems bundle the engine for CoreAudio on macOS, ALSA on Linux, or
    headless playback on either system.
  TEXT
  spec.homepage = "https://wavegraph.org"
  repo = "https://github.com/wavegraph-audio/wavegraph"
  tag = "wavegraph-ruby/v#{spec.version}"
  spec.metadata = {
    "bug_tracker_uri" => "#{repo}/issues",
    "documentation_uri" => "#{repo}/blob/#{tag}/wavegraph-ruby/README.md#two-303s-one-midi-channel",
    "source_code_uri" => "#{repo}/tree/#{tag}/wavegraph-ruby",
    "changelog_uri" => "#{repo}/blob/#{tag}/wavegraph-ruby/CHANGELOG.md"
  }
  spec.licenses = ["Apache-2.0", "MIT"]
  spec.required_ruby_version = ">= 3.1"
  spec.files = %w[README.md CHANGELOG.md LICENSE-APACHE LICENSE-MIT] +
    Dir["lib/**/*.rb", "examples/**/*.{rb,wg}", base: __dir__]
  spec.extra_rdoc_files = %w[README.md CHANGELOG.md]
  spec.rdoc_options = %w[--main README.md --title wavegraph.rb --exclude lib/wavegraph/native]
  spec.add_dependency "ffi", "~> 1.17"
end

# frozen_string_literal: true

require "fileutils"
require "open3"

module WaveGraphLicenses
  # Some crates publish the workspace license expression but omit the file.
  # Vendored from RustAudio/dasp@97c3bb9 and madsmtm/objc2@ee9a7ad
  # (including its original objc-rs MIT notice from 9961247).
  FALLBACKS = File.join(__dir__, "notices")

  def self.copy(host_dir, rust_target, manifests, destination)
    # Cargo tree selects the normal dependencies of each binary. Match
    # registry packages to their actual builds without fetching metadata
    # for unrelated applications in the workspace.
    registry = {}
    manifests.each do |id, directory|
      next unless id.start_with?("registry+")

      name, version = id.split("#").last.split("@")
      registry["#{name} v#{version}"] = directory
    end

    tree = ["cargo", "tree", "--locked", "--color", "never", "--target", rust_target,
            "--edges", "normal,no-proc-macro", "--prefix", "none"]
    host = output(*tree, "--no-default-features", "--features", "ffi", chdir: host_dir)
    client = output(*tree, chdir: File.expand_path("..", __dir__))
    (host + client).lines.map { |l| l.chomp.delete_suffix(" (*)") }.uniq.sort.each do |label|
      name, version, path = label.match(/\A(\S+) v(\S+)(?: \((.*)\))?\z/).captures
      directory = path || registry.fetch(label)
      files = Dir.children(directory).grep(/\A(?:licen[cs]e|copying|copyright|notice|unlicense)(?:$|[._-])/i)
                 .map { |f| File.join(directory, f) }.select { |f| File.file?(f) }
      if files.empty?
        case name
        when "dasp_sample"
          files << File.join(FALLBACKS, "dasp_sample-MIT")
        when /\Aobjc2(?:-|\z)/, "dispatch2", "block2"
          files << File.join(FALLBACKS, "objc2-MIT")
        else
          raise "No license notice found for #{label} in #{directory}"
        end
      end
      if name == "wavegraph-909"
        files.concat(%w[samples/README.md samples/LICENSE-CC0].map { |f| File.join(directory, f) })
      end

      crate_dir = File.join(destination, "#{name}-#{version}")
      FileUtils.mkdir_p(crate_dir)
      FileUtils.cp(files, crate_dir)
    end

    sysroot = output("rustc", "--print", "sysroot", chdir: host_dir).strip
    FileUtils.cp(File.join(sysroot, "share/doc/rust/COPYRIGHT-library.html"), destination)
  end

  def self.output(*command, chdir:)
    result, status = Open3.capture2(*command, chdir: chdir)
    raise "#{command.first} #{command[1]} failed" unless status.success?
    result
  end
  private_class_method :output
end

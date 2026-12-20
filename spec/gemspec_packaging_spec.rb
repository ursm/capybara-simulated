# frozen_string_literal: true
# The gemspec's file list is globs, and a glob that matches NOTHING is silent: `ext/native_cascade/*` stayed
# in `spec.files` for months after that directory was deleted, while the extension that replaced it —
# `ext/csim_native`, the one `spec.extensions` names — was never added. The built gem then carried the
# extconf.rb (RubyGems adds `extensions` to `files` itself) and none of the Rust it builds. These assertions
# are what makes that loud.
require 'rubygems'

RSpec.describe 'the gemspec' do
  let(:root) { File.expand_path('..', __dir__) }
  let(:spec) { Dir.chdir(root) { Gem::Specification.load('capybara-simulated.gemspec') } }

  it 'ships every file it declares' do
    absent = Dir.chdir(root) { spec.files.reject {|f| File.exist?(f) } }
    expect(absent).to be_empty
  end

  # …and the other way round: a glob left behind after a rename matches nothing and says nothing.
  it 'has no pattern in its file list that matches nothing' do
    # One pattern per line, read as the first quoted string on it — a trailing comment may hold quotes of its
    # own, so `scan` over the whole block picks up prose.
    patterns = File.read(File.join(root, 'capybara-simulated.gemspec'))[/spec\.files\s*=\s*Dir\[\n(.*?)^\s*\]/m, 1]
                   .to_s.lines.filter_map {|line| line[/\A\s*'([^']+)'/, 1] }
    expect(patterns).not_to be_empty, 'the file list is no longer a Dir[] of literals — update this spec'
    empty = Dir.chdir(root) { patterns.reject {|pattern| Dir[pattern].any? } }
    expect(empty).to be_empty
  end

  # A native gem whose extconf.rb ships without the crate it builds fails at install, not at build.
  it 'ships the crate each extension builds' do
    spec.extensions.each do |extconf|
      dir = File.dirname(extconf)
      expect(spec.files).to include(extconf)
      expect(spec.files).to include("#{dir}/Cargo.toml"), "#{dir}/Cargo.toml is not in spec.files"

      sources = Dir.chdir(root) { Dir.glob("#{dir}/src/**/*.rs") }
      expect(sources).not_to be_empty
      expect(sources - spec.files).to be_empty
    end
  end

  # …and every file that crate compiles in: an `include_str!` / `include_bytes!` target missing from the gem fails the
  # source install's build, as `ua.css` did.
  it 'ships every file the crate includes' do
    included = Dir.chdir(root) do
      spec.files.grep(/\.rs\z/).flat_map {|source|
        File.read(source).scan(/include_(?:str|bytes)!\(\s*"([^"]+)"\s*\)/).map {|(path)| File.join(File.dirname(source), path) }
      }
    end
    expect(included).not_to be_empty
    expect(included - spec.files).to be_empty
  end

  # RubyGems installs an extension at the path its extconf.rb names, under the gem's lib — a bare name at lib/ itself —
  # and a platform gem's build (cibuildgem) takes its directory from the same call; v8_runtime.rb loads the extension
  # from its own directory. `rake compile` puts it there whatever extconf.rb says, so only an install would notice
  # (ci.yml `install`).
  it 'builds each extension where the gem loads it' do
    spec.extensions.each do |extconf|
      target = File.read(File.join(root, extconf))[/^create_rust_makefile\('([^']+)'\)/, 1]
      expect(target).not_to be_nil, "#{extconf} no longer names its target literally — update this spec"
      loader = File.join(root, 'lib', File.dirname(target), 'v8_runtime.rb')
      expect(File.exist?(loader) && File.read(loader)).to include("require_relative '#{File.basename(target)}'")
    end
  end

  # A library Ruby has moved out of its default gems into its bundled ones loads under Bundler only for a bundle that
  # lists it: a require of one the gem does not depend on works in a bundle that happens to pull it in (Rails' does
  # `base64`) and raises LoadError in a leaner one. (minitest.rb is loaded by a suite that runs minitest.)
  it 'requires no bundled gem it does not depend on' do
    require 'bundled_gems'
    bundled  = Gem::BUNDLED_GEMS::SINCE.keys.map {|name| name.tr('-', '/') }
    required = Dir.chdir(root) do
      (spec.files.grep(/\.rb\z/) - ['lib/capybara/simulated/minitest.rb'] + spec.executables.map {|e| "#{spec.bindir}/#{e}" }).flat_map {|file|
        File.read(file).scan(/^\s*require\s+'([^']+)'/).flatten
      }
    end
    expect(required).not_to be_empty
    expect(required.uniq & bundled).to be_empty
  end
end

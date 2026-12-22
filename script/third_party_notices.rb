# frozen_string_literal: true

# Writes THIRD_PARTY_NOTICES.md: the third-party software the gems carry, and the license texts that ask to travel with
# it — the JavaScript packages bundled into the JavaScript every gem ships, and what the native extension (csim_native)
# links in, statically, into the platform gems' binary: each Rust crate the build compiles in for any platform a gem is
# built for, and the V8 the v8 crate links as a prebuilt static library, with the libraries that is built with. Run it
# after Cargo.lock changes, or a bundle's build records other packages (CI runs it with --check, which fails on a file
# it would change):
#
#   ruby script/third_party_notices.rb [--check]
#
# The JavaScript packages are those each bundle's build records as it makes it (script/bundled_packages.mjs) — one
# record per bundle the gemspec ships, in third_party_notices/js/ — each held to pnpm-lock.yaml: a lock bumped past a
# record fails the script until the bundles are built again.
#
# A crate's texts are the license files it ships (its repository's, for a git dependency); one that ships none — a few
# do, the stylo fork among them — gets the canonical text of the license it declares (third_party_notices/spdx/, its
# authors filled in). V8's are kept in third_party_notices/v8/, as the rusty_v8 release the v8 crate pins builds them
# (V8_COMPONENTS): bump them with the v8 crate.

require 'json'
require 'open3'
require 'yaml'

module ThirdPartyNotices
  ROOT = File.expand_path('..', __dir__)
  FILE = File.join(ROOT, 'THIRD_PARTY_NOTICES.md')
  DATA = File.join(__dir__, 'third_party_notices')

  # The JavaScript the gemspec ships: its bundles, each recorded by its build.
  JS_RECORDS = File.join(DATA, 'js')

  # The platforms the release builds a gem for (.github/workflows/release.yml), as Rust names them.
  TARGETS = %w[
    x86_64-unknown-linux-gnu
    aarch64-unknown-linux-gnu
    aarch64-apple-darwin
  ].freeze

  LICENSE_FILE = /\A(?:licen[cs]e|copying|copyright|notice|unlicense)/i

  # A license file inside a crate's own tree, of C it vendors and builds: zstd's, OpenH264's.
  VENDORED_LICENSES = {
    'zstd-sys'      => %w[zstd/LICENSE],
    'openh264-sys2' => %w[upstream/LICENSE]
  }.freeze

  # A crate whose manifest declares no license.
  DECLARED = {
    'rusty_racer' => 'MIT'  # the gem's own license (rusty_racer.gemspec)
  }.freeze

  # V8 as rusty_v8 150.4.0 — the v8 crate of that version — builds it into its static library: its submodules at that
  # tag, each license file as the upstream revision has it. A lock with another v8 fails the script, --check included,
  # until they are refreshed.
  V8_VERSION = '150.4.0'
  V8_COMPONENTS = [
    ['rusty_v8', 'MIT', 'https://github.com/denoland/rusty_v8 (v150.4.0)', 'rusty_v8.txt'],
    ['V8', 'BSD-3-Clause', 'https://github.com/denoland/v8 (ac1e239891)', 'v8.txt'],
    ['ICU', 'Unicode-3.0', 'https://chromium.googlesource.com/chromium/deps/icu (ee5f27adc2)', 'icu.txt'],
    ['Abseil', 'Apache-2.0', 'https://chromium.googlesource.com/chromium/src/third_party/abseil-cpp (d16e32215c)', 'abseil.txt'],
    ['libc++', 'Apache-2.0 WITH LLVM-exception', 'https://github.com/llvm/llvm-project (libcxx 5abc7f8397)', 'libcxx.txt'],
    ['libc++abi', 'Apache-2.0 WITH LLVM-exception', 'https://github.com/llvm/llvm-project (libcxxabi 8f11bb1d44)', 'libcxxabi.txt'],
    ['simdutf', 'MIT', 'https://github.com/simdutf/simdutf (f7356eed29)', 'simdutf.txt'],
    ['Highway', 'Apache-2.0 OR BSD-3-Clause', 'https://github.com/google/highway (2607d3b5b0)', 'highway.txt'],
    ['fast_float', 'MIT', 'https://github.com/fastfloat/fast_float (05087a303d)', 'fast_float.txt'],
    ['FP16', 'MIT', 'https://github.com/Maratyszcza/FP16 (3d2de18163)', 'fp16.txt'],
    ['Dragonbox', 'BSL-1.0', 'https://github.com/jk-jeon/dragonbox (beeeef91cf)', 'dragonbox.txt']
  ].freeze

  module_function

  # Every package the extension links for any of TARGETS — what its normal dependencies reach, but through no proc
  # macro (which runs in the compiler, as a build script does) — by `name version`.
  def packages
    TARGETS.each_with_object({}) do |target, found|
      out, status = Open3.capture2('cargo', 'metadata', '--format-version', '1', '--locked', '--filter-platform', target, chdir: ROOT)
      abort "cargo metadata failed for #{target}" unless status.success?
      meta     = JSON.parse(out)
      packages = meta['packages'].to_h {|p| [p['id'], p] }
      nodes    = meta['resolve']['nodes'].to_h {|n| [n['id'], n] }
      todo     = meta['workspace_members'].dup
      seen     = {}
      until todo.empty?
        id = todo.pop
        next if seen[id]

        seen[id] = true
        package = packages[id]
        next if package['targets'].all? {|t| t['kind'] == ['proc-macro'] }

        found["#{package['name']} #{package['version']}"] = package unless meta['workspace_members'].include?(id)
        nodes[id]['deps'].each do |dep|
          todo << dep['pkg'] if dep['dep_kinds'].any? {|kind| kind['kind'].nil? }
        end
      end
    end
  end

  # The license texts of `package`: the files it ships, or its repository's checkout's, or the canonical text of its
  # declared license.
  def texts(package)
    dir   = File.dirname(package['manifest_path'])
    files = license_files(dir)
    # (…a git dependency's crate a directory of its repository's checkout, whose root may hold the license)
    files = license_files(File.dirname(dir)) if files.empty? && package['source'].to_s.start_with?('git+')
    files += VENDORED_LICENSES.fetch(package['name'], []).map {|path| File.join(dir, path) }
    return files.map {|f| File.read(f).strip } unless files.empty?

    license(package).split(/\s+(?:OR|AND)\s+/).map {|spdx|
      template = File.join(DATA, 'spdx', "#{spdx.delete('()')}.txt")
      abort "#{package['name']}: no license file, and no canonical text of #{spdx}" unless File.exist?(template)
      File.read(template).strip.sub('{authors}', package['authors'].empty? ? "the #{package['name']} authors" : package['authors'].join(', '))
    }
  end

  def license_files(dir) = Dir.children(dir).grep(LICENSE_FILE).map {|f| File.join(dir, f) }.select {|f| File.file?(f) }.sort

  def license(package) = package['license'] || DECLARED.fetch(package['name']) { abort "#{package['name']} declares no license" }

  # Where `package`'s source is had: crates.io, or a git dependency's repository at the commit the build compiles.
  def source(package)
    case package['source']
    when /\Agit\+([^?#]+).*#(\h+)\z/ then "#{$1} (#{$2[0, 12]})"
    when /\Aregistry\+/                then 'crates.io'
    else abort "#{package['name']}: an unknown source #{package['source'].inspect}"
    end
  end

  # The records of the bundles the gemspec ships, one for each (and none for a bundle it does not), each package of them
  # at a version pnpm-lock.yaml resolves — a dependency of the project's own at the version its importer resolves.
  def js_records
    shipped  = Dir.chdir(ROOT) { Gem::Specification.load('capybara-simulated.gemspec').files.grep(/\.js\z/).sort }
    records  = Dir[File.join(JS_RECORDS, '*.json')].map {|path| JSON.parse(File.read(path)) }.sort_by {|record| record['bundle'] }
    recorded = records.map {|record| record['bundle'] }
    abort "the bundles shipped (#{shipped.join(', ')}) are not those recorded (#{recorded.join(', ')}): build them" unless shipped == recorded

    lock     = YAML.safe_load_file(File.join(ROOT, 'pnpm-lock.yaml'))
    locked   = lock.fetch('packages', {}).keys
    importer = lock.dig('importers', '.').values_at('dependencies', 'devDependencies').compact.reduce({}, :merge)
    records.flat_map {|record| record['packages'] }.each do |package|
      key   = "#{package['name']}@#{package['version']}"
      own   = importer[package['name']]
      stale = own ? own['version'].sub(/\(.*/, '') != package['version'] : !locked.include?(key)
      abort "#{key} is recorded, but pnpm-lock.yaml resolves another version: build the bundles" if stale
    end
    records
  end

  def render
    records = js_records
    js      = records.flat_map {|record| record['packages'] }.to_h {|package|
      ["#{package['name']} #{package['version']}", package]
    }.sort_by {|key, _| key.downcase }
    crates  = packages.sort_by {|key, _| key.downcase }
    v8     = crates.map(&:last).find {|package| package['name'] == 'v8' }
    abort "the lock's v8 is #{v8 && v8['version']}, V8_COMPONENTS #{V8_VERSION}'s: refresh them" unless v8 && v8['version'] == V8_VERSION
    # (…a text the components share given once, after the list of those it is the text of)
    groups = Hash.new {|h, k| h[k] = [] }
    js.each do |key, package|
      groups[package['texts']] << key
    end
    V8_COMPONENTS.each do |name, _, _, file|
      groups[[File.read(File.join(DATA, 'v8', file)).strip]] << name
    end
    crates.each do |key, package|
      groups[texts(package)] << key
    end
    out = +<<~MD
      # Third-party notices

      <!-- GENERATED by script/third_party_notices.rb from Cargo.lock and the bundles' package records — do not edit. -->

      Every gem of capybara-simulated — the source gem and each platform gem alike — ships the JavaScript packages
      below, bundled (and patched, as script/build_vendor.mjs says) into its JavaScript:
      #{records.map {|record| "`#{record['bundle']}`" }.join(', ')}.

      A platform gem also carries its native extension compiled, and the extension links in the rest of the software
      below; the source gem carries the extension's source, which the install compiles against the same crates. The
      OpenH264 decoder is built from its source, which Cisco's H.264 patent license does not cover: it covers Cisco's
      own binaries alone.

      Every crate's source is where its row says: crates.io, or a git repository at the commit the build compiles (the
      source gem's Cargo.lock pins each one). That is where the Source Code Form of the MPL-2.0 crates is available —
      the stylo style engine and its crates, from the modified fork named.

      ## JavaScript packages

      | Package | Version | License | Source |
      |---|---|---|---|
    MD
    js.each do |_, package|
      out << "| #{package['name']} | #{package['version']} | #{package['license']} | #{package['source']} |\n"
    end
    out << <<~MD

      ## V8 (rusty_v8's prebuilt static library)

      | Component | License | Source |
      |---|---|---|
    MD
    V8_COMPONENTS.each do |name, spdx, source, _|
      out << "| #{name} | #{spdx} | #{source} |\n"
    end
    out << "\n## Rust crates\n\n| Crate | Version | License | Source |\n|---|---|---|---|\n"
    crates.each do |_, package|
      out << "| #{package['name']} | #{package['version']} | #{license(package)} | #{source(package)} |\n"
    end
    out << "\n## License texts\n"
    groups.each do |texts, names|
      out << "\n### #{names.join(', ')}\n"
      texts.each do |text|
        out << "\n~~~~text\n#{text}\n~~~~\n"
      end
    end
    out
  end
end

if $PROGRAM_NAME == __FILE__
  text = ThirdPartyNotices.render
  if !ARGV.include?('--check')
    File.write(ThirdPartyNotices::FILE, text)
  elsif !File.exist?(ThirdPartyNotices::FILE) || File.read(ThirdPartyNotices::FILE) != text
    abort 'THIRD_PARTY_NOTICES.md is out of date: run ruby script/third_party_notices.rb'
  end
end

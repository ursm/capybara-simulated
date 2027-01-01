require_relative 'lib/capybara/simulated/version'

Gem::Specification.new do |spec|
  spec.name        = 'capybara-simulated'
  spec.version     = Capybara::Simulated::VERSION
  spec.authors     = ['Keita Urashima']
  spec.email       = ['ursm@ursm.jp']
  spec.summary     = 'In-process Capybara driver: a native DOM, style engine and box layout, with JavaScript on V8 — no browser'
  spec.description = "A Capybara driver that runs your pages in-process, with no browser to install or boot. A native extension (Rust) holds the DOM, styles the page with Servo's style engine and lays it out (block, inline, flex, grid, tables, text measured from the font files); the page's JavaScript runs on V8, linked in through rusty_racer. Requests go straight to your Rack app. Turbo, Stimulus, React and the rest run as they are, and the Capybara DSL is unchanged. Prebuilt gems ship the extension compiled; a source install builds it, which needs a Rust toolchain. Held to the web-platform-tests Chromium and Firefox use."
  spec.homepage    = 'https://github.com/ursm/capybara-simulated'
  spec.license     = 'MIT'

  spec.metadata = {
    'bug_tracker_uri'       => "#{spec.homepage}/issues",
    'changelog_uri'         => "#{spec.homepage}/blob/main/CHANGELOG.md",
    'rubygems_mfa_required' => 'true'
  }

  spec.required_ruby_version = '>= 3.3'

  spec.files = Dir[
    'lib/**/*.rb',
    'lib/capybara/simulated/js/*.js',  # bridge.bundle.js — NOT src/
    'lib/capybara/simulated/*.html',   # trace_viewer.html — the `trace` CLI's viewer template
    'vendor/js/*.js',
    'Cargo.toml', 'Cargo.lock',                     # the Rust workspace root (rb-sys builds from here)
    'ext/csim_native/src/**/*.rs',                  # the native extension's source (V8 engine + DOM + layout)
    'ext/csim_native/src/*.cc',                     # …and its C++ shim over V8 (build.rs compiles it)
    'ext/csim_native/src/*.css',                    # …and the UA style sheets it compiles in (`include_str!`)
    'ext/csim_native/build.rs',
    'ext/csim_native/Cargo.toml',
    'ext/csim_native/extconf.rb',
    'exe/*',
    'README.md',
    'CHANGELOG.md',
    'LICENSE',
    'THIRD_PARTY_NOTICES.md'                        # the JavaScript every gem bundles, and what a platform gem's extension links in (script/third_party_notices.rb)
  ]
  spec.bindir        = 'exe'
  spec.executables   = ['capybara-simulated']
  spec.require_paths = ['lib']

  # The native extension (Rust): the V8 engine (rusty_racer, linked as a library) + the native DOM,
  # built into one cdylib. A platform gem (x86_64-linux, aarch64-linux, arm64-darwin:
  # .github/workflows/release.yml) ships it precompiled, `extensions` cleared; this, the source gem, compiles
  # it at install — Rust (ext/csim_native/Cargo.toml `rust-version`), libclang, a C++20 compiler and the
  # network (README "Install").
  #
  # `spec.files` above has to carry the crate this builds — extconf.rb alone (which RubyGems adds here for
  # free) would ship a build script with nothing to build. `spec/gemspec_packaging_spec.rb` asserts that, and
  # that no pattern in the list matches nothing: `ext/native_cascade/*` outlived its directory by months
  # exactly because a dead glob is silent. A source install fetches rusty_racer's native source by its release
  # tag (ext/csim_native/Cargo.toml) — the version pinned below.
  spec.extensions = ['ext/csim_native/extconf.rb']

  spec.add_dependency 'capybara', '>= 3.37'
  spec.add_dependency 'rack',     '>= 2.2'
  # rb-sys drives the native extension's build (ext/csim_native/extconf.rb). Needed
  # only when compiling from source; a platform gem carries the compiled extension already.
  spec.add_dependency 'rb_sys', '~> 0.9'
  # The JS engine: V8 via rusty_v8. Its native engine is linked into csim_native (above); the gem
  # supplies the Ruby API around it — so the two are ONE version, the tag the crate is built from: a gem's
  # wrappers call into the native source of their own release, and another's may name a method this one
  # lacks. (0.2.6: `Context#function`, and a host argument's elements and entries defined, through no setter a
  # page put on `Array.prototype` / `Object.prototype`; 0.2.7: a Ruby fiber's stack bounds looked up once per stack,
  # not by reading /proc/self/maps for each new fiber; 0.2.8: a host object per realm, which `@` paths start from and
  # no script of a page's can reach; 0.2.9: `import()` the host settles later, with import attributes and its own
  # errors, synthetic JSON / CSS / text modules, an `import.meta` handler, host-defined options per script or module,
  # `Module#requests`, `Module#script_id` / `Script#script_id`; 0.2.10: builds for Ruby 4.1; 0.2.11: an
  # isolate built without the GVL, from one copy of the snapshot that all of them share.)
  spec.add_dependency 'rusty_racer', '0.2.11'
end

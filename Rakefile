require 'bundler/gem_tasks'
require 'digest'

# The native extension (Rust): V8 engine (rusty_racer, linked as a library) + the native DOM.
# `rake compile` builds ext/csim_native into lib/capybara/simulated/csim_native.<dlext> for dev/CI
# (the gem's own extension isn't auto-compiled by `bundle install` — that only happens for downstream
# consumers installing the source gem). `rake native gem` packages a platform gem for this machine, the
# extension precompiled; the release workflow's (cibuildgem) builds one per platform with a build per
# Ruby ABI, under lib/capybara/simulated/<major.minor>/ (v8_runtime.rb picks it).
require 'rb_sys/extensiontask'

GEMSPEC = Gem::Specification.load('capybara-simulated.gemspec')

RbSys::ExtensionTask.new('csim_native', GEMSPEC) do |ext|
  ext.lib_dir = 'lib/capybara/simulated'
end

# The extension as the platform gems ship it: optimized across its crates as one whole (stylo's code with ours), by a
# profile of what it runs — how often each function and branch of it is taken as the Hotwire bench, Capybara's own shared
# specs and the layout, style and Turbo specs run. Over the defaults `rake compile` builds with, about 8% fewer
# instructions over visits, finds and clicks, for a build of some 20 minutes: `rake compile` stays the one to work with,
# this the one to measure against a browser with.
#
# The profile is made in LLVM's format, by a build of its own that counts what it runs: it takes the `llvm-tools` of the
# Rust toolchain that compiles (`rustup component add llvm-tools`), or an `LLVM_PROFDATA` that reads its version. It is of
# the Rust alone: the cc crate hands rustc's profiling flags on to a clang, whose LLVM is not rustc's — on macOS the URL
# parser's C++, Apple's clang's, crashed in rustc's profiling runtime at its first URL. (…by the variables cc reads of the
# host's compiler, as the extension's Makefile sets CFLAGS and CXXFLAGS to Ruby's own.)
namespace :optimized do
  dir       = File.expand_path('tmp/pgo')
  env_file  = "#{dir}/env"
  whole     = {'CARGO_PROFILE_RELEASE_CODEGEN_UNITS' => '1', 'CARGO_PROFILE_RELEASE_LTO' => 'thin'}
  profiling = ->(flag) {
    unprofiled = '-fno-profile-generate -fno-profile-use'

    {'RUSTFLAGS' => flag, 'HOST_CFLAGS' => unprofiled, 'HOST_CXXFLAGS' => unprofiled}.to_h {|name, value|
      [name, [ENV[name], value].compact.join(' ')]
    }
  }

  desc 'Profile what the extension runs, for an optimized build: its environment, in tmp/pgo/env (no extension is left installed)'
  task :profile do
    profdata = ENV['LLVM_PROFDATA'] || Dir["#{`rustc --print sysroot`.chomp}/lib/rustlib/*/bin/llvm-profdata"].first
    abort 'rake: no llvm-profdata: `rustup component add llvm-tools`, or set LLVM_PROFDATA' unless profdata

    rm_rf dir
    begin
      # (…the build's own scripts and macros count too, as they compile: theirs is kept out of the profile)
      sh whole.merge(profiling.("-Cprofile-generate=#{dir}/build")), 'rake', 'compile'

      trainings = {
        'bench' => %w[bench/scenarios.rb],
        'specs' => Dir['spec/{capybara_shared/shard,layout,style,turbo}_*_spec.rb']
      }
      trainings.each do |name, files|
        # (…a spec that fails is the suite's to tell of: what ran is profiled all the same — but a file that doesn't load
        # has RSpec run none of them)
        env = {'BENCH_DRIVER' => 'simulated', 'LLVM_PROFILE_FILE' => "#{dir}/#{name}/%m_%p.profraw"}
        sh env, 'rspec', '--format', 'progress', '--failure-exit-code', '0', '--error-exit-code', '1', *files
      end
      sh profdata, 'merge', '-o', "#{dir}/merged.profdata", *Dir["#{dir}/{#{trainings.keys.join(',')}}/*.profraw"]
    ensure
      rm_f Dir['lib/capybara/simulated/csim_native.*']
    end

    # (…a name of its contents' own: cargo builds anew for other flags, not for another file of the same name)
    path = "#{dir}/#{Digest::SHA256.file("#{dir}/merged.profdata").hexdigest[0, 16]}.profdata"
    mv "#{dir}/merged.profdata", path
    File.write env_file, profiling.("-Cprofile-use=#{path}").map {|name, value| "#{name}=#{value}\n" }.join
  end

  desc 'Compile the extension as the platform gems ship it (some 20 minutes)'
  task compile: :profile do
    sh whole.merge(File.readlines(env_file, chomp: true).to_h {|line| line.split('=', 2) }), 'rake', 'compile'
  end
end

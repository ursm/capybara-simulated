require 'mkmf'
require 'rb_sys/mkmf'

# Built where the gem requires it (lib/capybara/simulated/csim_native, v8_runtime.rb): the path is the extension's install
# directory under the gem's lib — a bare name would put it at lib/csim_native — and a platform gem's build
# (release.yml) reads the same path off this call.
create_rust_makefile('capybara/simulated/csim_native') do |r|
  # A Ruby extension leaves Ruby's C API for the interpreter that loads it to resolve. Linux links a shared library
  # with undefined symbols as a matter of course; Apple's linker refuses unless told to look them up at load. rb-sys
  # passes that flag to csim_native's own link only, but rusty_racer (crate-type lib + cdylib) is linked as a cdylib
  # of its own too when built as a dependency, and that link needs it as well. It has to go through RUSTFLAGS: the
  # Makefile exports RUSTFLAGS, which overrides any `.cargo/config.toml` rustflags.
  r.extra_rustflags = ['-C', 'link-arg=-Wl,-undefined,dynamic_lookup'] if RbConfig::CONFIG['host_os'].include?('darwin')
end

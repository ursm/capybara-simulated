require 'mkmf'
require 'rb_sys/mkmf'

# Built where the gem requires it (lib/capybara/simulated/csim_native, v8_runtime.rb): the path is the extension's install
# directory under the gem's lib — a bare name would put it at lib/csim_native — and a platform gem's build
# (release.yml) reads the same path off this call.
create_rust_makefile('capybara/simulated/csim_native')

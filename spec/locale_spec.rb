# frozen_string_literal: true

require 'json'
require 'open3'
require 'rbconfig'
require 'spec_helper'
require 'tmpdir'

# The driver's own files are UTF-8 whatever the locale says. A process of its own each time: Ruby takes the encoding
# it reads files in from the environment as it starts, and the snapshot is built once a process.
RSpec.describe 'a process whose locale is not UTF-8' do
  lib = File.expand_path('../lib', __dir__)
  exe = File.expand_path('../exe/capybara-simulated', __dir__)

  %w[C C.UTF-8].each do |locale|
    it "boots the driver with no snapshot cached (#{locale})" do
      script = <<~'RUBY'
        # encoding: utf-8
        require 'capybara/simulated'

        page = <<~HTML
          <!doctype html>
          <p>café</p>
          <button onclick="document.title = '日本'">押す</button>
        HTML
        session = Capybara::Session.new(:simulated, ->(_) { [200, {'content-type' => 'text/html; charset=utf-8'}, [page]] })
        session.visit '/'
        session.click_button '押す'
        puts [Encoding.default_external.name, session.find('p').text, session.title].map(&:dump)
      RUBY

      Dir.mktmpdir do |dir|
        env         = {'LC_ALL' => locale, 'RUBYOPT' => nil, 'CSIM_SNAPSHOT_CACHE' => nil, 'CSIM_SNAPSHOT_CACHE_DIR' => dir}
        out, status = Open3.capture2e(env, RbConfig.ruby, '-I', lib, '-e', script)
        external    = locale == 'C' ? 'US-ASCII' : 'UTF-8'

        expect(status).to be_success, out
        expect(out.lines(chomp: true)).to eq([external, 'café', '日本'].map(&:dump))
      end
    end

    it "renders a trace (#{locale})" do
      Dir.mktmpdir do |dir|
        trace = File.join(dir, 'trace.json')
        File.write trace, JSON.generate({metadata: {title: '日本'}, steps: []})
        html        = File.join(dir, 'view.html')
        out, status = Open3.capture2e(
          {'LC_ALL' => locale, 'RUBYOPT' => nil},
          RbConfig.ruby, '-I', lib, exe, 'trace', trace, '-o', html, '--no-open'
        )

        expect(status).to be_success, out
        expect(File.read(html, encoding: 'UTF-8')).to include('日本')
      end
    end
  end
end

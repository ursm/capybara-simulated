# frozen_string_literal: true

require 'spec_helper'
require 'tmpdir'
require_relative 'support/wpt_runner'

# Which tests of a WICG proposal, out of scope for that, the gate has audited again (WptRunner.wicg_drift): those whose
# `<link rel=help>`, or the META.yml of whose directory where a test has none, names the proposal no more.
RSpec.describe WptRunner do
  # The drift of a tree of `files`, each of its tests out of scope as WICG's.
  def drift(files)
    Dir.mktmpdir do |root|
      files.each do |rel, text|
        path = File.join(root, rel)
        FileUtils.mkdir_p File.dirname(path)
        File.write path, text
      end
      stub_const 'WptRunner::ROOT', root
      described_class.instance_variable_set :@directory_specs, nil
      tests = files.keys.reject {|rel| rel.end_with?('META.yml') }
      allow(described_class).to receive(:out_of_scope).and_return(tests.to_h {|rel| [rel, [{'name' => 'x', 'reason' => '[WICG] a proposal'}]] })
      described_class.wicg_drift
    end
  ensure
    described_class.instance_variable_set :@directory_specs, nil
  end

  it 'finds a test whose help link names WICG no more' do
    expect(drift(
      'a/wicg.html' => '<link rel="help" href="https://wicg.github.io/a/">',
      'a/std.html'  => '<link rel="help" href="https://html.spec.whatwg.org/">'
    )).to eq('a/std.html' => ['https://html.spec.whatwg.org/'])
  end

  it "goes by the META.yml of its directory for one with no link, but not by a whole suite's" do
    expect(drift(
      'suite/META.yml'          => "spec: https://w3c.github.io/suite/\n",
      'suite/x.any.js'          => '',
      'suite/wicg/META.yml'     => "spec: https://wicg.github.io/b/\n",
      'suite/wicg/in/y.any.js'  => '',
      'suite/moved/META.yml'    => "spec: https://w3c.github.io/suite/\n",
      'suite/moved/in/z.any.js' => ''
    )).to eq('suite/moved/in/z.any.js' => ['https://w3c.github.io/suite/'])
  end
end

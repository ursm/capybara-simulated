# frozen_string_literal: true

require 'spec_helper'
require_relative 'support/wpt_allowlist_file'

RSpec.describe WptAllowlistFile do
  let(:long) { "dom/#{'long-' * 30}name.html" }

  let(:source) {
    <<~YAML
      # The header,
      #
      # by hand.
      ---
      a.html:
      - One
      - "[harness] ERROR"
      # Why b fails.
      # - on two lines
      b.html: HARNESS_ERROR
      c.html:
      - name: a name wrapped by hand
          over two lines
        reason: 'quoted: by hand'
      ? #{long}
      : - One
      # The end.
    YAML
  }

  let(:contents) {
    {
      'a.html' => ['One', '[harness] ERROR'],
      'b.html' => 'HARNESS_ERROR',
      'c.html' => [{'name' => 'a name wrapped by hand over two lines', 'reason' => 'quoted: by hand'}],
      long     => ['One']
    }
  }

  subject(:file) { described_class.new(source) }

  it 'leaves a file as it is written where nothing changed, whatever order it is told in' do
    expect(YAML.safe_load(source)).to eq(contents)
    expect(file.update(contents)).to eq(source)
    expect(file.update(contents.merge('a.html' => contents['a.html'].reverse).to_a.reverse.to_h)).to eq(source)
  end

  it 'writes what changed alone, under the comment it had' do
    changed = contents.except('c.html').merge('b.html' => ['Two'], 'aa.html' => ['Three'])
    text    = file.update(changed)

    expect(YAML.safe_load(text)).to eq(changed)
    expect(text.lines - source.lines).to eq(["aa.html:\n", "- Three\n", "b.html:\n", "- Two\n"])
    expect(text).to include("aa.html:\n- Three\n# Why b fails.\n# - on two lines\nb.html:\n- Two\n? dom/")
  end

  it 'counts a name that fails twice' do
    twice = contents.merge('a.html' => ['One', 'One', '[harness] ERROR'])
    expect(YAML.safe_load(file.update(twice))).to eq(twice)
  end

  it 'names what it drops a comment with' do
    expect(file.noted_without(contents)).to eq([])
    expect(file.noted_without({})).to eq(['b.html'])
    expect(file.update({})).to eq("# The header,\n#\n# by hand.\n---\n# The end.\n")
  end

  it 'has the allowlists of the gate as they are written' do
    %w[wpt_expected_failures wpt_out_of_scope].each do |name|
      source = File.read(File.expand_path("support/#{name}.yml", __dir__))
      expect(described_class.new(source).update(YAML.safe_load(source))).to eq(source), name
    end
  end
end

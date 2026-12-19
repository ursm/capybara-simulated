# frozen_string_literal: true

require 'capybara/simulated'

# What is worked out of a module's source is kept by the source object a memo keeps — frozen — and by no other, the
# latest ones asked about, within a count and a byte bound, the oldest let go of first.
RSpec.describe Capybara::Simulated::RuntimeShared do
  subject(:shared) { described_class }

  around do |example|
    kept, bytes = shared.instance_variable_get(:@text_facts), shared.instance_variable_get(:@text_facts_bytes)
    shared.instance_variable_set(:@text_facts, {}.compare_by_identity)
    shared.instance_variable_set(:@text_facts_bytes, 0)
    example.run
  ensure
    shared.instance_variable_set(:@text_facts, kept)
    shared.instance_variable_set(:@text_facts_bytes, bytes)
  end

  def kept = shared.instance_variable_get(:@text_facts).keys

  it 'keeps the facts of a frozen source by its identity, of no other' do
    a = +'export default 1'
    expect(shared.text_facts(a)).to be_nil
    a.freeze
    shared.text_facts(a)[:requests] = []
    expect(shared.text_facts(a)).to eq(requests: [])
    expect(shared.text_facts('export default 1'.dup.freeze)).to eq({})
  end

  it 'lets the oldest go past the count, a hit made the newest' do
    stub_const("#{described_class}::TEXT_FACTS_KEPT", 2)
    a, b, c = %w[a b c].map {|s| s.dup.freeze }
    shared.text_facts(a)
    shared.text_facts(b)
    shared.text_facts(a)
    shared.text_facts(c)
    expect(kept).to eq([a, c])
  end

  it 'lets the oldest go past the bytes, one source past them alone kept' do
    stub_const("#{described_class}::TEXT_FACTS_BYTES", 10)
    a, b, big = ['x' * 6, 'y' * 4, 'z' * 20].map(&:freeze)
    shared.text_facts(a)
    shared.text_facts(b)
    expect(kept).to eq([a, b])
    shared.text_facts(big)
    expect(kept).to eq([big])
    expect(shared.instance_variable_get(:@text_facts_bytes)).to eq(20)
  end
end

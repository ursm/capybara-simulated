# frozen_string_literal: true

require 'capybara/simulated'

# What the driver keeps of a process's work by its content, up to so many bytes.
RSpec.describe Capybara::Simulated::BytesLru do
  let(:entry) { 100_000 + described_class::ENTRY_BYTES }
  let(:lru) { described_class.new(entry * 3) }

  def put(key, bytes = 100_000) = lru.store(key, key.to_s, bytes)

  it 'lets the least recently used go past its limit' do
    %i[a b c].each {|key| put(key) }
    expect(lru[:a]).to eq('a')
    put :d
    expect(%i[a b c d].select {|key| lru.key?(key) }).to eq(%i[a c d])
    expect(lru.bytes).to eq(entry * 3)
  end

  it 'counts what it has once, whatever is stored again or deleted' do
    3.times { put :a }
    expect(lru.bytes).to eq(entry)
    expect(lru.delete(:a)).to eq('a')
    expect([lru.bytes, lru.delete(:a), lru[:a]]).to eq([0, nil, nil])
  end

  it 'keeps the last one whatever its size, and as many small ones as weigh its limit' do
    put :a
    put :huge, 1 << 30
    expect([lru.size, lru[:huge]]).to eq([1, 'huge'])
    1000.times {|n| put(n, 0) }
    expect(lru.size).to eq(entry * 3 / described_class::ENTRY_BYTES)
  end
end

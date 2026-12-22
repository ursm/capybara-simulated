# frozen_string_literal: true

require 'open3'

# `bin/ci-shard` splits the suite between CI jobs that each compute their own part. The one thing it
# must never do is drop a file: a spec that lands in no shard runs nowhere, and no job turns red for
# it. So the parts of a split are disjoint and together are exactly the files `rspec spec` loads.
RSpec.describe 'bin/ci-shard' do
  def root = File.expand_path('..', __dir__)

  def shard(arg)
    out, status = Open3.capture2(File.join(root, 'bin/ci-shard'), arg)
    expect(status).to be_success
    out.lines(chomp: true)
  end

  it 'splits every spec file into disjoint parts' do
    all = Dir.chdir(root) { Dir['spec/**/*_spec.rb'] }.sort
    [1, 2, 3, 4].each do |total|
      parts = (1..total).map {|index| shard("#{index}/#{total}") }
      expect(parts.flatten.sort).to eq(all)
      expect(parts.flatten.uniq.size).to eq(all.size)
    end
  end

  it 'gives the same split on every call' do
    expect(shard('2/3')).to eq(shard('2/3'))
  end

  it 'refuses a shard outside its split' do
    _out, _err, status = Open3.capture3(File.join(root, 'bin/ci-shard'), '4/3')
    expect(status).not_to be_success
  end
end

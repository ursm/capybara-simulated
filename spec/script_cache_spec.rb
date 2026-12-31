# frozen_string_literal: true

require 'capybara/simulated'
require 'tmpdir'

# The on-disk V8 code cache: a blob no process has read or written for `STALE_S` goes, the version-tag directories that
# leaves empty with it — every asset rebuild's bundle is a new body, every V8 upgrade a new tag — and a read marks a blob
# used, so one a warm suite only ever reads stays.
RSpec.describe Capybara::Simulated::ScriptCache do
  around do |example|
    Dir.mktmpdir do |dir|
      saved = ENV['CSIM_SCRIPT_CACHE_DIR']
      ENV['CSIM_SCRIPT_CACHE_DIR'] = dir
      example.run
    ensure
      ENV['CSIM_SCRIPT_CACHE_DIR'] = saved
    end
  end

  def blob(tag, name, age)
    path = File.join(described_class.dir, tag, name)
    FileUtils.mkdir_p(File.dirname(path))
    File.binwrite(path, 'x')
    File.utime(Time.now - age, Time.now - age, path)
    path
  end

  it 'deletes the stale blobs, and the directories that leaves empty' do
    stale_s  = described_class::STALE_S
    old_tag  = blob('old-v8', 'aaa.bin', stale_s + 60)
    stale    = blob('cur-v8', 'm-bbb.bin', stale_s + 60)
    fresh    = blob('cur-v8', 'ccc.bin', 60)
    half     = blob('cur-v8', 'ddd.bin.123.456.tmp', stale_s + 60)

    described_class.send(:prune)

    expect([old_tag, stale, half].select {|f| File.exist?(f) }).to be_empty
    expect(File).to exist(fresh)
    expect(Dir).not_to exist(File.dirname(old_tag))
  end

  it 'marks a blob read from disk used' do
    sha  = 'e' * 64
    path = blob('tag', "#{sha}.bin", described_class::STALE_S + 60)
    expect(described_class.lookup(sha, 'tag')).to eq('x')
    expect(Time.now - File.mtime(path)).to be < 60
  end

  # (…a big inline script that carries a request's own data is a source, and a blob, of its own on every visit)
  it 'holds so many bytes of blobs, the others on disk' do
    held_before = described_class.instance_variable_get(:@mem)
    described_class.instance_variable_set :@mem, Capybara::Simulated::BytesLru.new(16 << 20)
    size = (1 << 20) + 4321
    30.times {|n| described_class.store(format('%064d', n), 'tag', n.chr * size) }
    described_class.flush!
    GC.start
    held = ObjectSpace.each_object(String).count {|s| s.bytesize == size }
    expect(held).to be_between(10, 18)
    expect(described_class.lookup(format('%064d', 0), 'tag')).to eq("\0" * size)
  ensure
    described_class.instance_variable_set :@mem, held_before
  end
end

# frozen_string_literal: true

require 'capybara/simulated'
require 'rack/files'
require 'tmpdir'
require_relative 'support/session_teardown'
require_relative 'support/poll_until'

# A Rack body is read as a server writes it (Browser#read_rack_body): a body of one chunk is taken as it is, its buffer
# shared rather than copied, so a body that writes its buffer again — for its next chunk, or as it is closed — still reads
# as every chunk it gave, in order, framed by a Content-Length or not; and a file a body names (`to_path`) reads as the
# parts its `each` gives, and one that names none (`to_path` nil) as its `each` gives it.
RSpec.describe 'a Rack body read by the host' do
  # A body that yields each of `parts` through ONE String it rewrites, and overwrites as it is closed — big enough that a
  # copy of it is no embedded one.
  def reusing_body(parts)
    buf  = +''
    body = Object.new
    body.define_singleton_method(:each) do |&blk|
      parts.each do |part|
        buf.replace(part)
        blk.call(buf)
      end
    end
    body.define_singleton_method(:close) { buf.replace('z' * 5000) }
    body
  end

  # A body that names no file: Rack lets `to_path` answer nil, and the body is then read through `each`.
  def unnamed_body(text)
    body = [text]
    body.define_singleton_method(:to_path) { nil }
    body
  end

  def body_app(parts, dir)
    files = Rack::Files.new(dir)
    lambda {|env|
      case env['PATH_INFO']
      when '/framed'   then [200, {'content-type' => 'text/plain', 'content-length' => parts.sum(&:bytesize).to_s}, reusing_body(parts)]
      when '/unframed' then [200, {'content-type' => 'text/plain'}, reusing_body(parts)]
      when '/one'      then [200, {'content-type' => 'text/plain'}, reusing_body(parts.take(1))]
      when '/file.txt' then files.call(env)
      when '/unnamed'  then [200, {'content-type' => 'text/plain', 'content-length' => '5000'}, unnamed_body('f' * 5000)]
      else [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><body>']]
      end
    }
  end

  it 'reads every chunk of a body that rewrites its buffer, a body of one chunk whole, and a served file or one naming none whole' do
    parts = %w[a b c].map { _1 * 5000 }
    Dir.mktmpdir do |dir|
      File.write(File.join(dir, 'file.txt'), ('d' * 20_000) + ('e' * 100))
      s = simulated_session(body_app(parts, dir))
      s.visit '/'
      s.execute_script(<<~JS)
        window.got = null;
        Promise.all(['/framed', '/unframed', '/one', '/file.txt', '/unnamed'].map((u) => fetch(u).then((r) => r.text())))
          .then((all) => { window.got = all.map((t) => t.replace(/(.)\\1*/g, (run, c) => c + run.length)); });
      JS
      expect(poll_until { s.evaluate_script('window.got') }).to eq(%w[a5000b5000c5000 a5000b5000c5000 a5000 d20000e100 f5000])
    end
  end
end

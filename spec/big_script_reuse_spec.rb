# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'

# A classic script past the bytecode cache's threshold that a window runs again — the same bundle on the next page — is
# compiled in the engine against the isolate's compilation cache (script.rs `scriptCompiledBefore`), and its text, which
# the HTTP cache answers every page with, is the V8 string the isolate already holds (subresource_obtain.rs
# `held_text_in`). Neither may run anything but the text the page was answered with.
RSpec.describe 'a big classic script run again' do
  pad = "\n#{'// pad' * 12_000}\n"

  it 'runs on every page, the text the cache answers with whole' do
    app = lambda {|env|
      case env['PATH_INFO']
      when '/big.js'
        [200, {'content-type' => 'text/javascript', 'cache-control' => 'max-age=3600'}, ["window.ran = (window.ran || 0) + 1; window.tag = 'é';#{pad}"]]
      else
        [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><meta charset=utf-8><script src="/big.js"></script>']]
      end
    }
    s = simulated_session(app)
    3.times do |i|
      s.visit "/p#{i}"
      expect(s.evaluate_script('[window.ran, window.tag]')).to eq([1, 'é'])
    end
  end

  it 'runs the text it is answered with now, not one of the same URL and length it ran before' do
    served = 0
    app = lambda {|env|
      case env['PATH_INFO']
      when '/big.js'
        served += 1
        [200, {'content-type' => 'text/javascript', 'cache-control' => 'no-store'}, ["window.version = '#{served.odd? ? 'A' : 'B'}';#{pad}"]]
      else
        [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><meta charset=utf-8><script src="/big.js"></script>']]
      end
    }
    s = simulated_session(app)
    versions = 4.times.map {|i|
      s.visit "/p#{i}"
      s.evaluate_script('window.version')
    }
    expect(versions).to eq(%w[A B A B])
  end

  it 'reports what it throws, and its parse error, on every page as on the first' do
    app = lambda {|env|
      case env['PATH_INFO']
      when '/throws.js'
        [200, {'content-type' => 'text/javascript', 'cache-control' => 'max-age=3600'}, ["var pad = 0;#{pad}throw new Error('big');\n"]]
      when '/broken.js'
        [200, {'content-type' => 'text/javascript', 'cache-control' => 'max-age=3600'}, ["var pad = 0;#{pad}var = ;\n"]]
      else
        page = <<~HTML
          <!DOCTYPE html><meta charset=utf-8>
          <script>window.seen = []; onerror = (m, f, l, c) => { seen.push([m.replace(/^Uncaught /, ''), f, l, c]); };</script>
          <script src="/throws.js"></script><script src="/broken.js"></script>
        HTML
        [200, {'content-type' => 'text/html'}, [page]]
      end
    }
    s = simulated_session(app)
    seen = 3.times.map {|i|
      s.visit "/p#{i}"
      s.evaluate_script('seen')
    }
    expect(seen.uniq.size).to eq(1)
    expect(seen[0].map {|e| e[0, 3] }).to eq(
      [['Error: big', 'http://www.example.com/throws.js', 3], ["SyntaxError: Unexpected token '='", 'http://www.example.com/broken.js', 3]]
    )
  end

  it 'runs in a frame its parent runs it in too, once in each' do
    app = lambda {|env|
      case env['PATH_INFO']
      when '/big.js'
        [200, {'content-type' => 'text/javascript', 'cache-control' => 'max-age=3600'}, ["window.ran = (window.ran || 0) + 1;#{pad}"]]
      when '/frame'
        [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><meta charset=utf-8><script src="/big.js"></script>']]
      else
        [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><meta charset=utf-8><script src="/big.js"></script><iframe src="/frame"></iframe>']]
      end
    }
    s = simulated_session(app)
    2.times do |i|
      s.visit "/p#{i}"
      expect(s.evaluate_script('[window.ran, frames[0].ran]')).to eq([1, 1])
    end
  end

  it 'runs in a window of its own isolate, which holds none of the texts its opener’s does' do
    app = lambda {|env|
      case env['PATH_INFO']
      when '/big.js'
        [200, {'content-type' => 'text/javascript', 'cache-control' => 'max-age=3600'}, ["window.ran = 'big';#{pad}"]]
      else
        [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><meta charset=utf-8><script src="/big.js"></script><a href="/other" target="_blank">o</a>']]
      end
    }
    s = simulated_session(app)
    s.visit '/'
    popup = s.window_opened_by { s.click_link 'o' }
    s.within_window(popup) do
      expect(s.evaluate_script('window.ran')).to eq('big')
    end
  end
end

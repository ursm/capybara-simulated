# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/raster'
require_relative 'support/session_teardown'
require_relative 'support/poll_until'

# HTML "react to environment changes" (image_requests.rs `react`): an `<img>` with a `srcset`, or in a `<picture>`, selects its
# source again as the viewport its `media` and its `sizes` ask of is resized, and one whose `sizes` is `auto` as its own width
# changes. The figures are Chrome 159's and Firefox 162's, measured 2026-12-30, but where a comment tells them apart.
RSpec.describe 'images in a resized viewport' do
  IMAGE_ENVIRONMENT_READ = <<~'JS'
    const read = (id) => { const i = document.getElementById(id); return `${i.currentSrc.replace(/.*\//, '')} ${i.naturalWidth} ${i.complete}`; };
  JS

  def session_of(body, requested = [])
    simulated_session(lambda {|env|
      path = env['PATH_INFO']
      next [200, {'content-type' => 'text/html'}, ["<!doctype html><meta charset=utf-8><body style='margin:0'>#{body}"]] if path == '/'

      requested << path.delete_prefix('/')
      next [404, {}, []] if path == '/none'

      size = path[/\d+/].to_i
      [200, {'content-type' => 'image/png', 'cache-control' => 'no-store'}, [Raster.png(size, size, "\0".b * (size * size * 3))]]
    }).tap {|session|
      session.current_window.resize_to 400, 300
      session.visit '/'
      session.execute_script(<<~JS)
        window.log = [];
        for (const i of document.images) i.onload = i.onerror = (e) => log.push(`${i.id} ${e.type}`);
      JS
    }
  end
  def read(session, id)
    session.evaluate_script("(() => { #{IMAGE_ENVIRONMENT_READ} return read(#{id.to_json}) })()")
  end
  # (…the page rendered meanwhile, which looks at the widths of the images)
  def settled(session, id, expected)
    poll_until {
      session.evaluate_async_script('setTimeout(arguments[0], 20)')
      read(session, id) == expected
    }
    expect(read(session, id)).to eq(expected)
  end

  it 'select the source for the viewport it is now' do
    requested = []
    session   = session_of(<<~HTML, requested)
      <picture><source media="(min-width: 600px)" srcset="/p64"><img id=p src="/p16"></picture>
      <img id=w srcset="/w40 400w, /w80 800w" sizes=100vw>
      <img id=x srcset="/x16 1x, /x32 2x">
      <img id=s src="/s16">
    HTML
    %w[p w x s].zip(['p16 16 true', 'w40 40 true', 'x16 16 true', 's16 16 true']).each {|id, first| settled(session, id, first) }
    requested.clear
    session.execute_script('log.length = 0')
    session.current_window.resize_to 800, 600
    settled(session, 'p', 'p64 64 true')
    settled(session, 'w', 'w80 80 true')
    expect([requested.sort, session.evaluate_script('log.sort()')]).to eq([%w[p64 w80], ['p load', 'w load']])
    # (…back again: Chrome keeps the wider image a `srcset` has loaded, Firefox and HTML select anew)
    session.current_window.resize_to 400, 300
    settled(session, 'p', 'p16 16 true')
    settled(session, 'w', 'w40 40 true')
    expect(session.evaluate_script('log.length')).to eq(4)
  end

  # (…the image itself is no other, so no `load`, where HTML fires one)
  it 'size the same source by its new density' do
    session = session_of('<img id=i srcset="/i16 16w" sizes=100vw>')
    settled(session, 'i', 'i16 400 true')
    session.execute_script('log.length = 0')
    session.current_window.resize_to 800, 600
    settled(session, 'i', 'i16 800 true')
    expect(session.evaluate_script('[document.images[0].getBoundingClientRect().width, log]')).to eq([800, []])
  end

  # (…no `error`, as in HTML and Chrome — but no old image kept either, as neither engine keeps it, where HTML does)
  it 'show none where the source selected is none, or cannot be had' do
    session = session_of(<<~HTML)
      <picture><source media="(max-width: 500px)" srcset="/a16"><img id=a></picture>
      <picture><source media="(min-width: 501px)" srcset="/none"><img id=b src="/b16"></picture>
    HTML
    settled(session, 'a', 'a16 16 true')
    settled(session, 'b', 'b16 16 true')
    session.execute_script('log.length = 0')
    session.current_window.resize_to 800, 600
    settled(session, 'a', ' 0 true')
    settled(session, 'b', 'none 0 true')
    expect(session.evaluate_script('log')).to eq([])
  end

  it 'show the old image until the new one has come' do
    session = session_of('<picture><source media="(min-width: 600px)" srcset="/p64"><img id=p src="/p16"></picture>')
    settled(session, 'p', 'p16 16 true')
    session.execute_script("#{IMAGE_ENVIRONMENT_READ} matchMedia('(min-width: 600px)').onchange = () => log.push(read('p'))")
    session.current_window.resize_to 800, 600
    settled(session, 'p', 'p64 64 true')
    expect(session.evaluate_script('log')).to eq(['p16 16 false', 'p load'])
  end

  it 'select in a frame by the frame’s own viewport, and by the width the image is laid out at' do
    session = session_of(<<~HTML)
      <iframe style="width: 100px; border: 0" srcdoc='<body style="margin: 0"><img srcset="/f16 100w, /f64 800w" sizes="100vw">'></iframe>
      <img id=auto loading=lazy style="width: 50px" srcset="/z16 50w, /z64 300w" sizes=auto>
    HTML
    settled(session, 'auto', 'z16 16 true')
    session.execute_script("document.getElementById('auto').style.width = '300px'; document.querySelector('iframe').style.width = '800px'")
    settled(session, 'auto', 'z64 64 true')
    in_frame = 'document.querySelector("iframe").contentDocument.images[0].currentSrc.replace(/.*\\//, "")'
    expect(poll_until { session.evaluate_script(in_frame) == 'f64' }).to be true
  end
end

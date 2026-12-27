# frozen_string_literal: true

require 'capybara/simulated'
require 'tmpdir'
require_relative 'support/raster'
require_relative 'support/session_teardown'

# An SVG image drawn at the size it is shown at, whose viewport that is (ext/csim_native/src/svg_image.rs `Vector`): its
# own `viewBox` and `preserveAspectRatio` place what it draws there, and one with no `viewBox` is stretched from the size it
# has, on each axis it has one. Every figure is Chrome 159's and Firefox 162's, but where the two part: there the spec's,
# which is Firefox's for one of `preserveAspectRatio="none"` (its `viewBox` a ratio still: SVG 2 §8.12) and for the
# `preserveAspectRatio` of an SVG `<image>` (in place of the file's own: SVG 2 §12.3), and Chrome's for a border's image
# (CSS Backgrounds 3 §5.1) and for one drawn on a canvas (whose size is the default object size, HTML §4.12.5.1.14).
RSpec.describe 'the size of an SVG image' do
  # …each of the same picture, 40 × 20: `R` a red quarter, `B` a blue one, `G` a green circle, on `-` grey.
  roots = {
    none:  '',
    vb:    'viewBox="0 0 40 20"',
    vbn:   'viewBox="0 0 40 20" preserveAspectRatio="none"',
    vbs:   'viewBox="0 0 40 20" preserveAspectRatio="xMinYMin slice"',
    w40:   'width="40"',
    vbw80: 'viewBox="0 0 40 20" width="80"',
    wh:    'width="40" height="20"',
    whvb:  'width="80" height="60" viewBox="0 0 40 20"'
  }
  # …shown in a box of 60 × 40, yellow under it (a space).
  cases = {
    'img'                => '<img src="%s">',
    'img contain'        => '<img src="%s" style="object-fit:contain">',
    'img cover'          => '<img src="%s" style="object-fit:cover">',
    'img none'           => '<img src="%s" style="object-fit:none">',
    'background'         => '<div style="background:url(%s) no-repeat"></div>',
    'background contain' => '<div style="background:url(%s) 0 0/contain no-repeat"></div>',
    'background 30px'    => '<div style="background:url(%s) 0 0/30px auto no-repeat"></div>',
    'border-image'       => '<div style="box-sizing:border-box;border:10px solid;border-image:url(%s) 25%% fill"></div>',
    'svg image'          => '<svg><image href="%s" width="60" height="40"/></svg>',
    'svg image slice'    => '<svg><image href="%s" width="60" height="40" preserveAspectRatio="xMinYMin slice"/></svg>',
    'canvas'             => '<canvas width="60" height="40" data-src="%s"></canvas>'
  }
  # What shows at every tenth pixel of the box, from the fifth.
  shown = {
    'img' => {
      none:  'RRG---/--BB--/------/------',
      vb:    'RRR-G-/RRR-G-/---BBB/      ',
      vbn:   'RRR-G-/RRR-G-/---BBB/---BBB',
      vbs:   'RRRR-G/RRRR-G/----BB/----BB',
      w40:   'RRR-G-/---BBB/------/------',
      vbw80: 'RRR-G-/RRR-G-/---BBB/      ',
      wh:    'RRR-G-/RRR-G-/---BBB/---BBB',
      whvb:  'RRR-G-/RRR-G-/---BBB/      '
    },
    'img contain' => {
      none:  'RRG---/--BB--/------/------',
      vb:    'RRR-G-/RRR-G-/---BBB/      ',
      vbn:   'RRR-G-/RRR-G-/---BBB/      ',
      vbs:   'RRR-G-/RRR-G-/---BBB/      ',
      w40:   'RRR-G-/---BBB/------/------',
      vbw80: 'RRR-G-/RRR-G-/---BBB/      ',
      wh:    'RRR-G-/RRR-G-/---BBB/      ',
      whvb:  '      /RRR-G-/---BBB/      '
    },
    'img cover' => {
      none:  'RRG---/--BB--/------/------',
      vb:    'RRR-GG/RRR-GG/---BBB/---BBB',
      vbn:   'RRR-GG/RRR-GG/---BBB/---BBB',
      vbs:   'RRR-GG/RRR-GG/---BBB/---BBB',
      w40:   'RRR-G-/---BBB/------/------',
      vbw80: 'RRR-GG/RRR-GG/---BBB/---BBB',
      wh:    'RRR-GG/RRR-GG/---BBB/---BBB'
    },
    'img none' => {
      none:  'RRG---/--BB--/------/------',
      vb:    'RRR-G-/RRR-G-/---BBB/      ',
      vbn:   'RRR-G-/RRR-G-/---BBB/      ',
      vbs:   'RRR-G-/RRR-G-/---BBB/      ',
      w40:   'RRR-G-/---BBB/------/------',
      vbw80: 'RRR-GG/RRR-GG/---BBB/---BBB',
      wh:    '      / RRG- / --BB /      ',
      whvb:  'RRR-GG/RRR-GG/---BBB/---BBB'
    },
    'background' => {
      none:  'RRG---/--BB--/------/------',
      vb:    'RRR-G-/---BBB/---BBB/      ',
      vbn:   'RRR-G-/---BBB/---BBB/      ',
      vbs:   'RRR-G-/---BBB/---BBB/      ',
      w40:   'RRG-  /--BB  /----  /----  ',
      vbw80: 'RRRR-G/RRRR-G/----BB/----BB',
      wh:    'RRG-  /--BB  /      /      ',
      whvb:  '      /RRRR-G/RRRR-G/----BB'
    },
    'background contain' => {
      none:  'RRG---/--BB--/------/------',
      vb:    'RRR-G-/---BBB/---BBB/      ',
      vbn:   'RRR-G-/---BBB/---BBB/      ',
      vbs:   'RRR-G-/---BBB/---BBB/      ',
      w40:   'RRR-G-/---BBB/------/------',
      vbw80: 'RRR-G-/---BBB/---BBB/      ',
      wh:    'RRR-G-/---BBB/---BBB/      ',
      whvb:  '      /RRRGG /---BB /      '
    },
    'background 30px' => {
      none:  'RRG   /--B   /---   /---   ',
      vb:    'R-G   /      /      /      ',
      vbn:   'R-G   /      /      /      ',
      vbs:   'R-G   /      /      /      ',
      w40:   'R-G   /-BB   /---   /---   ',
      vbw80: 'R-G   /      /      /      ',
      wh:    'R-G   /      /      /      '
    },
    'border-image' => {
      none:  'RRGG--/--BB--/------/------',
      vb:    'RRR-G-/RRR-G-/---BBB/---BBB',
      vbn:   'RRR-G-/RRR-G-/---BBB/---BBB',
      vbs:   'RRR-G-/RRR-G-/---BBB/---BBB',
      w40:   'RRR-G-/---BBB/------/------',
      vbw80: 'RRR-G-/RRR-G-/---BBB/---BBB',
      wh:    'RRR-G-/RRR-G-/---BBB/---BBB',
      whvb:  '      /RRR-G-/---BBB/      '
    },
    'svg image' => {
      none:  'RRG---/--BB--/------/------',
      vb:    'RRR-G-/RRR-G-/---BBB/      ',
      vbn:   'RRR-G-/RRR-G-/---BBB/      ',
      vbs:   'RRR-G-/RRR-G-/---BBB/      ',
      w40:   'RRR-G-/---BBB/------/------',
      vbw80: 'RRR-G-/RRR-G-/---BBB/      ',
      wh:    'RRR-G-/RRR-G-/---BBB/---BBB',
      whvb:  'RRR-G-/RRR-G-/---BBB/      '
    },
    'svg image slice' => {
      none:  'RRG---/--BB--/------/------',
      vb:    'RRRR-G/RRRR-G/----BB/----BB',
      vbn:   'RRRR-G/RRRR-G/----BB/----BB',
      vbs:   'RRRR-G/RRRR-G/----BB/----BB',
      w40:   'RRR-G-/---BBB/------/------',
      vbw80: 'RRRR-G/RRRR-G/----BB/----BB',
      wh:    'RRR-G-/RRR-G-/---BBB/---BBB',
      whvb:  'RRRR-G/RRRR-G/----BB/----BB'
    },
    'canvas' => {
      none:  'RRG---/--BB--/------/------',
      vb:    'RRR-G-/RRR-G-/---BBB/---BBB',
      vbn:   'RRR-G-/RRR-G-/---BBB/---BBB',
      vbs:   'RRR-G-/RRR-G-/---BBB/---BBB',
      w40:   'RRR-G-/---BBB/------/------',
      vbw80: 'RRR-G-/RRR-G-/---BBB/---BBB',
      wh:    'RRR-G-/RRR-G-/---BBB/---BBB',
      whvb:  '      /RRR-G-/---BBB/      '
    }
  }
  colors = {'R' => [255, 0, 0], 'B' => [0, 0, 255], 'G' => [0, 128, 0], '-' => [204, 204, 204], ' ' => [255, 238, 0]}

  def session_of(files, body, viewport: [800, 450])
    app = lambda {|env|
      path = env['PATH_INFO'].delete_prefix('/')
      next [200, {'content-type' => 'text/html'}, ["<!DOCTYPE html><meta charset=utf-8><style>body{margin:0}</style>#{body}"]] if path.empty?

      root = files[path.delete_suffix('.svg').to_sym]
      next [404, {}, []] unless root

      [200, {'content-type' => 'image/svg+xml'}, [<<~SVG]]
        <svg xmlns="http://www.w3.org/2000/svg" #{root}><rect width="100%" height="100%" fill="#ccc"/><rect width="20" height="10" fill="red"/><rect x="20" y="10" width="20" height="10" fill="blue"/><circle cx="30" cy="5" r="5" fill="green"/></svg>
      SVG
    }
    Capybara.register_driver(:sim_svg_images) {|a| Capybara::Simulated::Driver.new(a, viewport: viewport) }
    simulated_session(app, mode: :sim_svg_images).tap {|session| session.visit '/' }
  end

  def shot(session)
    Dir.mktmpdir {|dir|
      path = File.join(dir, 'shot.png')
      session.driver.save_screenshot(path)
      Raster.read(path)
    }
  end

  it 'is its viewport, in every place an image is drawn' do
    cells = roots.keys.each_with_index.flat_map {|file, row|
      cases.values.each_with_index.map {|content, column|
        "<section style=\"left:#{column * 70}px;top:#{row * 50}px\">#{format(content, "#{file}.svg")}</section>"
      }
    }
    session = session_of(roots, <<~HTML)
      <style>section{position:absolute;width:60px;height:40px;background:#fe0;overflow:hidden}section>*{display:block;width:60px;height:40px}</style>
      #{cells.join}
      <script>
        for (const canvas of document.querySelectorAll('canvas')) {
          const image = new Image();
          image.onload = () => { canvas.getContext('2d').drawImage(image, 0, 0, 60, 40); canvas.className = 'drawn'; };
          image.src = canvas.dataset.src;
        }
      </script>
    HTML
    expect(session).to have_css('canvas.drawn', count: roots.size)
    image = shot(session)
    found = cases.keys.each_with_index.to_h {|name, column|
      [name, roots.keys.each_with_index.to_h {|file, row|
        lines = [5, 15, 25, 35].map {|y|
          [5, 15, 25, 35, 45, 55].map {|x|
            pixel = image[(column * 70) + x, (row * 50) + y].first(3)
            colors.min_by {|_, color| color.zip(pixel).sum {|a, b| (a - b)**2 } }.first
          }.join
        }
        [file, lines.join('/')]
      }]
    }
    # (…but where a sample lies on an edge of it)
    found['img cover'].delete(:whvb)
    found['background 30px'].delete(:whvb)
    expect(found).to eq(shown)
  end

  it 'sizes an SVG `<image>` by the natural size and the ratio it has' do
    session = session_of(roots, roots.keys.map {|file| "<svg><image href=\"#{file}.svg\" width=\"60\"/></svg>" }.join)
    sizes   = session.evaluate_script(<<~JS)
      [...document.querySelectorAll('image')].map(image => { const box = image.getBBox(); return `${box.width}x${box.height}`; })
    JS
    # (…one with no `viewBox` and not both sizes no ratio: as tall as its natural height, or the 150 of none)
    expect(roots.keys.zip(sizes).to_h).to eq(
      none: '60x150', vb: '60x30', vbn: '60x30', vbs: '60x30', w40: '60x150', vbw80: '60x30', wh: '60x30', whvb: '60x45'
    )
  end

  # Chrome's, and HTML's: "If image's media data has no natural dimensions …, and either options's resizeWidth or options's
  # resizeHeight is not present, then return a promise rejected with an "InvalidStateError" DOMException" (Firefox makes one
  # of 300 × 150).
  it 'makes no ImageBitmap of one with no size, but at the size asked for' do
    session = session_of(roots, '')
    made    = session.evaluate_async_script(<<~JS)
      const done = arguments[0];
      (async () => {
        const out = [];
        for (const file of ['none', 'w40', 'wh']) {
          const image = new Image();
          image.src = file + '.svg';
          await image.decode();
          for (const options of [{}, {resizeWidth: 120}, {resizeWidth: 120, resizeHeight: 40}]) {
            out.push(await createImageBitmap(image, options).then(made => `${made.width}x${made.height}`, error => error.name));
          }
        }
        done(out);
      })();
    JS
    expect(made).to eq(%w[InvalidStateError InvalidStateError 120x40 InvalidStateError InvalidStateError 120x40 40x20 120x60 120x40])
  end

  # (…of more than 2^24 pixels, the most of one that is painted)
  {
    'drawn'                       => 'context.drawImage(image, 0, 0)',
    'drawn in part'               => 'context.drawImage(image, 2060, 0, 80, 20, 2060, 0, 80, 20)',
    'tiled'                       => "context.fillStyle = context.createPattern(image, 'repeat'); context.fillRect(0, 0, 4200, 20)",
    'as an ImageBitmap'           => 'context.drawImage(await createImageBitmap(image), 0, 0)',
    'as an ImageBitmap of a part' => 'context.drawImage(await createImageBitmap(image, 2060, 0, 80, 20), 2060, 0)'
  }.each do |how, draw|
    it "has every pixel of a large one, #{how}" do
      read = session_of(roots, '').evaluate_async_script(<<~JS)
        const done = arguments[0];
        (async () => {
          const image = new Image();
          image.src = 'data:image/svg+xml,' + encodeURIComponent('<svg xmlns="http://www.w3.org/2000/svg" width="4200" height="4200"><rect width="2100" height="4200" fill="red"/><rect x="2100" width="2100" height="4200" fill="blue"/></svg>');
          await image.decode();
          const context = Object.assign(document.createElement('canvas'), {width: 4200, height: 20}).getContext('2d');
          #{draw};
          done([2095, 2105].map(x => context.getImageData(x, 10, 1, 1).data.join()));
        })().catch(error => done(String(error)));
      JS
      expect(read).to eq(['255,0,0,255', '0,0,255,255'])
    end
  end

  it 'enlarges a large one from no fewer pixels than its own' do
    read = session_of(roots, '').evaluate_async_script(<<~JS)
      const done = arguments[0];
      (async () => {
        const image = new Image();
        image.src = 'data:image/svg+xml,' + encodeURIComponent('<svg xmlns="http://www.w3.org/2000/svg" width="6000" height="4000"><rect width="2999" height="4000" fill="red"/><rect x="2999" width="2" height="4000" fill="lime"/><rect x="3001" width="2999" height="4000" fill="blue"/></svg>');
        await image.decode();
        const context = Object.assign(document.createElement('canvas'), {width: 200, height: 20}).getContext('2d');
        context.translate(100, 0);
        context.scale(3, 3);
        context.drawImage(image, -3000, 0);
        done([90, 98, 100, 108].map(x => context.getImageData(x, 10, 1, 1).data.join()));
      })().catch(error => done(String(error)));
    JS
    expect(read).to eq(['255,0,0,255', '0,255,0,255', '0,255,0,255', '0,0,255,255'])
  end

  it 'draws nothing of one whose viewBox is of no area' do
    read = session_of(roots, '').evaluate_async_script(<<~JS)
      const done = arguments[0];
      Promise.all(['width="40" height="20" viewBox="0 0 0 20"', 'viewBox="0 0 0 0"'].map(async root => {
        const image = new Image();
        image.src = 'data:image/svg+xml,' + encodeURIComponent(`<svg xmlns="http://www.w3.org/2000/svg" ${root}><rect width="40" height="20"/></svg>`);
        await image.decode();
        const context = Object.assign(document.createElement('canvas'), {width: 40, height: 20}).getContext('2d');
        context.drawImage(image, 0, 0, 40, 20);
        return context.getImageData(10, 10, 1, 1).data.join();
      })).then(done, error => done(String(error)));
    JS
    expect(read).to eq(['0,0,0,0'] * 2)
  end
end

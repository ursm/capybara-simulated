# frozen_string_literal: true
require 'digest'
require 'fileutils'
require 'json'
require 'socket'
require 'tmpdir'

# The layout a shape is held to: what the page's own geometry API answers —
# every element's border box, its client rects and its used margins and padding, and every text node's line boxes —
# recorded in a golden file and compared on every run, with the Rust walk asserted to have laid the page out.
#
# A golden is RECORDED with `CSIM_LAYOUT_GOLDEN=record` (or `rerecord`, which drops what the run did not reach — run
# the whole file). The goldens first recorded were the answers the Rust walk, a JS walk and a JS layout all agreed on,
# held to them while both still existed (2026-10-02); a shape recorded since is the Rust walk's answer, and is worth
# holding against the browsers before it is recorded. Where an answer is KNOWN to differ from Chrome the spec says so
# beside it with Chrome's figure (`expect_shared_gap`); a golden is a regression guard, not a claim of conformance. What
# it cannot see is a pseudo-element's box, which no DOM API answers.
#
# One file per spec file (`spec/fixtures/layout_golden/<spec>.json`), keyed by the body's digest, the body kept beside
# its boxes so a diff reads as a page. The figures are those of the specs' own fonts (fonts.rb), as every Chrome-pinned
# figure in these specs is, and the browsers render the pages below in the same ones.
#
# Where a browser's answer differs, the entry says so: `chrome` and `firefox` hold that browser's snapshot of each node
# more than BROWSER_TOLERANCE off the golden, by index. `CSIM_LAYOUT_GOLDEN=browsers` (script/golden_vs_browsers.rb)
# writes them, rendering every page the run compared in the headless browser as the example's own app serves it. A node
# both note alike is a bug of ours, by CLAUDE.md's rule 1. A layout that moves off its golden onto a browser's figures is
# reported as a fix to re-record rather than a regression, and recording keeps the notes the new boxes still differ from.
module LayoutGolden
  MODE = ENV['CSIM_LAYOUT_GOLDEN']
  RECORD = %w[record rerecord].include?(MODE)
  COMPARE = MODE == 'browsers'
  DIR = File.expand_path('../fixtures/layout_golden', __dir__)
  # `body` and everything under it in tree order: an element as its tag and border box, then — where it has any — its
  # client rects (an inline box's fragments; a block's one rect is its box, and is left out) and its used margins and
  # padding (the resolved values `getComputedStyle` reports); a text node as `#text` and its line boxes — its range's
  # client rects, one per line it is on, its font's content box tall (text_geometry.rs `text_rects`).
  SNAPSHOT_JS = <<~JS
    (() => {
      const r4 = (r) => [r.x, r.y, r.width, r.height];
      const out = [];
      const walker = document.createTreeWalker(document.body, NodeFilter.SHOW_ELEMENT | NodeFilter.SHOW_TEXT);
      for (let n = walker.currentNode; n; n = walker.nextNode()) {
        if (n.nodeType === Node.TEXT_NODE) {
          if (!n.data.trim()) continue;
          const range = document.createRange();
          range.selectNodeContents(n);
          out.push(['#text', [...range.getClientRects()].map(r4)]);
          continue;
        }
        const box = n.getBoundingClientRect(), rects = [...n.getClientRects()];
        const entry = [n.localName, r4(box)], more = {};
        const one = rects.length === 1 && rects[0].x === box.x && rects[0].y === box.y && rects[0].width === box.width && rects[0].height === box.height;
        if (!one) more.rects = rects.map(r4);
        const cs = getComputedStyle(n);
        const edges = ['margin', 'padding'].flatMap((p) => ['top', 'right', 'bottom', 'left'].map((s) => parseFloat(cs[`${p}-${s}`]) || 0));
        if (edges.some((v) => v !== 0)) more.edges = edges;
        if (Object.keys(more).length) entry.push(more);
        out.push(entry);
      }
      return out;
    })()
  JS
  TOLERANCE = 0.01
  # Chrome's figures are in 1/64 px, Firefox's in 1/60, and their text advances are rounded their own ways: within half a
  # pixel, they agree.
  BROWSER_TOLERANCE = 0.5

  @files = {}
  @recorded = {}
  @dirty = {}
  @rendered = []
  class << self
    def file(spec_path)
      path = File.join(DIR, "#{File.basename(spec_path, '.rb')}.json")
      @recorded[path] ||= File.exist?(path) ? JSON.parse(File.read(path)) : {}
      @files[path] ||= MODE == 'rerecord' ? {} : @recorded[path]
      [path, @files[path]]
    end

    # The new boxes, with the browsers' notes of the entry they replace that they still differ from (none, where the
    # page's nodes changed).
    def record(path, key, entry)
      was   = @recorded[path][key]
      notes = was && was['boxes'].size == entry['boxes'].size ? was.slice(*BrowserSnapshot::BROWSERS.keys) : {}
      @files[path][key] = entry.merge(notes.filter_map {|browser, boxes|
        left = boxes.reject {|i, box| near?(entry['boxes'][i.to_i], box, BROWSER_TOLERANCE) }
        [browser, left] unless left.empty?
      }.to_h)
      @dirty[path] = true
    end

    # A browser's answer — the golden with its figures in place of the nodes they note — or nil where it agrees.
    def browser_answer(entry, browser)
      return unless entry[browser]

      entry['boxes'].each_with_index.map {|box, i| entry[browser].fetch(i.to_s, box) }
    end

    def queue_for_browsers(path, key, app)
      @rendered << [path, key, app]
    end

    # Every queued page rendered in each browser, and its entry's notes rewritten from the answers.
    def annotate_from_browsers
      pages = @rendered.uniq {|path, key, _| [path, key] }
      BrowserSnapshot::BROWSERS.each_key do |browser|
        BrowserSnapshot.each(browser, pages.map(&:last)) do |i, snapshot|
          path, key, = pages[i]
          annotate(path, key, browser, snapshot)
        end
        @files.each do |path, store|
          puts "#{File.basename(path)}: #{store.count {|_, entry| entry[browser] }} of #{store.size} goldens differ from #{browser.capitalize}"
        end
      end
    end

    # A text node the golden holds no line boxes for — one recorded before text had any, or none rendered — is not
    # compared, or every one would be noted.
    def annotate(path, key, browser, snapshot)
      entry = @files[path][key]
      return warn("#{entry['body']}: #{browser.capitalize} gave no snapshot") unless snapshot

      boxes = entry['boxes']
      notes = snapshot.each_index.reject {|i|
        boxes[i] == ['#text', []] || near?(snapshot[i], boxes[i], BROWSER_TOLERANCE)
      }.to_h {|i| [i.to_s, snapshot[i]] }
      entry.delete(browser)
      entry[browser] = notes unless notes.empty?
      @dirty[path] = true
    end

    def flush
      @dirty.each_key do |path|
        FileUtils.mkdir_p(DIR)
        # One shape a line, so a diff names the shapes that moved.
        lines = @files[path].sort.map {|key, entry| "  #{key.to_json}: #{entry.to_json}" }
        File.write(path, "{\n#{lines.join(",\n")}\n}\n")
      end
      @dirty.clear
    end

    def near?(got, want, tolerance = TOLERANCE)
      return (got - want).abs <= tolerance if got.is_a?(Numeric) && want.is_a?(Numeric)
      return got.keys == want.keys && got.all? {|k, v| near?(v, want[k], tolerance) } if got.is_a?(Hash) && want.is_a?(Hash)
      return got == want unless got.is_a?(Array) && want.is_a?(Array)

      got.size == want.size && got.zip(want).all? {|g, w| near?(g, w, tolerance) }
    end
  end

  # Pages as a headless browser lays them out: each example's app served over HTTP (so the page's own requests — a font —
  # reach it), with a script in its head that takes SNAPSHOT_JS once the page and its fonts have loaded, posts it back
  # and goes on to the next page, which is served from the same address.
  module BrowserSnapshot
    # Each opens a viewport of the driver's 1024 x 768, its scrollbars taking no room.
    BROWSERS = {
      'chrome' => lambda {|profile, url|
        [
          ENV.fetch('CSIM_CHROME_BIN', '/usr/bin/google-chrome-stable'),
          '--headless=new',
          '--disable-gpu',
          '--hide-scrollbars',
          '--no-first-run',
          # (…a WINDOW that size under `--headless=new` has a 1024 x 681 viewport — its browser UI is drawn: 855 tall is
          # the window whose viewport is 768, measured)
          '--window-size=1024,855',
          "--user-data-dir=#{profile}",
          url
        ]
      },
      'firefox' => lambda {|profile, url|
        # The fonts of a page that names none are Chrome's, and so the driver's, not fontconfig's own; and its sandbox lets
        # a content process read no font outside the system's directories: it would draw every glyph as a missing one. The
        # face of a character those fonts lack is found before the page is laid out, not some time after.
        prefs = {
          'gfx.font_rendering.fallback.async'            => false,
          'font.name.serif.x-western'                    => 'Times New Roman',
          'font.name.sans-serif.x-western'               => 'Arial',
          'font.size.monospace.x-western'                => 13,
          'security.sandbox.content.read_path_whitelist' => "#{evenly_rounded_fonts}/",
          'ui.useOverlayScrollbars'                      => 1
        }
        File.write File.join(profile, 'user.js'), prefs.map {|name, value| "user_pref(#{name.to_json}, #{value.to_json});\n" }.join
        # (…in a kiosk the window is the viewport, and the headless screen's size.)
        [
          {
            'FONTCONFIG_FILE'     => File.join(evenly_rounded_fonts, 'fonts.conf'),
            'MOZ_HEADLESS_WIDTH'  => '1024',
            'MOZ_HEADLESS_HEIGHT' => '768'
          },
          ENV.fetch('CSIM_FIREFOX_BIN', '/usr/bin/firefox-bin'),
          '--headless',
          '--no-remote',
          '--profile',
          profile,
          '--kiosk',
          url
        ]
      }
    }.freeze
    JOBS    = 8
    TIMEOUT = 30
    SCRIPT  = <<~HTML.strip
      <script>addEventListener('load', () => document.fonts.ready.then(async () => {
        const next = await fetch('/snapshot', {method: 'POST', body: JSON.stringify(#{SNAPSHOT_JS.strip})});
        location.replace(await next.text());
      }));</script>
    HTML

    # The specs' fonts for Firefox, which rounds a face's ascent and descent to whole pixels as Chrome does only where
    # they are its typographic ones, and UP where they are its `hhea` table's, a pixel or two more a line: the faces of
    # spec/fonts/ with their `hhea` figures as their typographic ones too, and marked as to be set by those.
    def self.evenly_rounded_fonts
      @evenly_rounded_fonts ||= Dir.mktmpdir.tap {|dir|
        at_exit { FileUtils.rm_rf dir }
        source = File.dirname(ENV.fetch('FONTCONFIG_FILE'))
        Dir.each_child(source) do |name|
          font = File.binread(File.join(source, name))
          faces = name.end_with?('.ttc') ? font[12, 4 * font[8, 4].unpack1('N')].unpack('N*') : [0]
          faces.each {|face| use_hhea_as_typographic(font, face) } if name.end_with?('.ttf', '.ttc')
          File.binwrite File.join(dir, name), font
        end
      }
    end

    def self.use_hhea_as_typographic(font, face)
      tables = Array.new(font[face + 4, 2].unpack1('n')) {|i| font[face + 12 + (16 * i), 16].unpack('a4 x4 N') }.to_h
      hhea, os2 = tables.values_at('hhea', 'OS/2')
      font[os2 + 68, 6] = font[hhea + 4, 6]
      font[os2 + 62, 2] = [font[os2 + 62, 2].unpack1('n') | (1 << 7)].pack('n')
    end

    # Yields the index of each app and the snapshot of its page, nil where the browser gave none.
    def self.each(browser, apps)
      left = Queue.new
      apps.each_index {|i| left << i }
      left.close
      lock = Mutex.new
      evenly_rounded_fonts if browser == 'firefox'
      Array.new(JOBS) {
        Thread.new do
          server = Server.new
          while (i = left.pop)
            # (…twice: under load the odd browser hangs before the page has loaded. A new one takes over from it.)
            snapshot = server.take(browser, apps[i]) || server.take(browser, apps[i])
            lock.synchronize { yield i, snapshot }
          end
        ensure
          server&.close
        end
      }.each(&:join)
    end

    # One browser at a time, led from page to page: its script's POST is answered with the next page's address once
    # there is one.
    class Server
      def initialize
        @socket = TCPServer.new('127.0.0.1', 0)
        @origin = "http://127.0.0.1:#{@socket.addr[1]}"
        @pages  = 0
        @thread = Thread.new { loop { Thread.new(@socket.accept) {|socket| serve(socket) } } }
      end

      def take(browser, app)
        @app = app
        url  = "#{@origin}/?#{@pages += 1}"
        @pid ? @nexts << url : launch(browser, url)
        snapshot = @snapshots.pop(timeout: TIMEOUT)
        quit unless snapshot
        snapshot && JSON.parse(snapshot)
      end

      def close
        quit
        @thread.kill
        @socket.close
      end

      private

      def launch(browser, url)
        @snapshots = Queue.new
        @nexts     = Queue.new
        @profile   = Dir.mktmpdir
        @pid       = Process.spawn(*BROWSERS.fetch(browser).call(@profile, url), out: File::NULL, err: File::NULL, pgroup: true)
      end

      def quit
        return unless @pid

        Process.kill 'KILL', -@pid
        Process.wait @pid
        @pid = nil
        FileUtils.rm_rf @profile
      end

      def serve(socket)
        verb, target = socket.gets.to_s.split
        return unless target

        length = 0
        until (line = socket.gets.to_s.strip).empty?
          length = $1.to_i if line =~ /\Acontent-length: *(\d+)/i
        end
        if verb == 'POST' && target == '/snapshot'
          @snapshots << socket.read(length)
          return respond(socket, 200, {'content-type' => 'text/plain'}, @nexts.pop)
        end

        status, headers, body = @app.call(Rack::MockRequest.env_for("#{@origin}#{target.sub(/\A\/\?\d+\z/, '/')}"))
        content = ''.b
        body.each {|chunk| content << chunk.b }
        # (…in the head, or where the parser will open one: after the doctype.)
        if headers['content-type'].to_s.start_with?('text/html')
          content.insert(content =~ /<head[^>]*>/i ? $~.end(0) : content[/\A<!doctype[^>]*>/i].to_s.size, SCRIPT)
        end
        respond socket, status, headers, content
      rescue IOError, SystemCallError
        nil
      ensure
        socket.close
      end

      def respond(socket, status, headers, content)
        socket.write "HTTP/1.1 #{status} OK\r\n"
        headers.each {|name, value| socket.write "#{name}: #{value}\r\n" unless name.casecmp?('content-length') }
        socket.write "content-length: #{content.bytesize}\r\ncache-control: no-store\r\nconnection: close\r\n\r\n"
        socket.write content
      end
    end
  end

  # `body` laid out on the example group's own `page` (or `app`, a variant of it `variant` names in the key — a stable
  # string, as the key must be the same on every Ruby), held to its golden — or, recording, recorded. The session goes
  # as soon as the shape is read: a loop of shapes in one example otherwise keeps every page's realm alive to its end
  # (1.3 GB where one at a time is 200 MB).
  def expect_layout_golden(body, app: page(body), variant: nil)
    path, store = LayoutGolden.file(RSpec.current_example.metadata[:file_path])
    key = Digest::SHA256.hexdigest([body, variant].compact.join("\0"))[0, 16]
    with_simulated_session(app) do |session|
      session.visit '/'
      got = session.evaluate_script(SNAPSHOT_JS)
      # The answer is the RUST walk's, the one production lays out with — so it took the page.
      declines = session.driver.browser.instance_variable_get(:@runtime).call('nativeLayoutStats')['rustFellBack']
      expect(declines).to eq({}), "#{body}: the Rust walk declined"
      if RECORD
        LayoutGolden.record(path, key, {'body' => body, 'variant' => variant, 'boxes' => got}.compact)
      else
        entry = store[key]
        expect(entry).not_to be_nil, "#{body}: no golden — record it with CSIM_LAYOUT_GOLDEN=record"
        LayoutGolden.queue_for_browsers(path, key, app) if COMPARE
        want = entry['boxes']
        bad = got.each_index.reject {|i| LayoutGolden.near?(got[i], want[i]) }
        moved = got.size != want.size || bad.any?
        # Asked FIRST: the move a fix makes would otherwise read as a regression below.
        agrees = BrowserSnapshot::BROWSERS.keys.select {|browser|
          answer = LayoutGolden.browser_answer(entry, browser)
          answer && LayoutGolden.near?(got, answer, BROWSER_TOLERANCE)
        }
        expect(moved && agrees.any?).to(
          be(false),
          "#{body}: layout moved from its golden and now AGREES with #{agrees.join(' and ')} — a fix, not a regression: re-record it"
        )
        expect(moved).to(
          be(false),
          "#{body}: layout moved from its golden (#{got.size} nodes, #{want.size} recorded):\n" +
            bad.first(5).map {|i| "  got  #{got[i].inspect}\n  want #{want[i].inspect}" }.join("\n")
        )
      end
    end
  end
end

RSpec.configure do |c|
  c.include LayoutGolden
  c.after(:suite) do
    LayoutGolden.annotate_from_browsers if LayoutGolden::COMPARE
    LayoutGolden.flush
  end
end

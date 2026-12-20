# frozen_string_literal: true

require 'capybara/simulated'
require 'tmpdir'
require_relative 'support/session_teardown'

# The parts of Capybara's driver contract the driver answers as its other drivers do: an async script that throws, the
# arguments it is handed, a window's close, a node of another frame, a select rebuilt under an action, a pop-up's
# permissions, and the Playwright page a Playwright-written suite reaches for.
RSpec.describe 'the driver contract' do
  let(:app) {
    ->(env) {
      body = case env['PATH_INFO']
      when '/popup' then '<!doctype html><meta charset=utf-8><title>popup</title><p id=pop>POPUP</p>'
      when '/frame' then '<!doctype html><meta charset=utf-8><div class=card><span class=title>inner</span></div>'
      else
        <<~HTML
          <!doctype html><meta charset=utf-8><title>main</title>
          <button id=open onclick="window.open('/popup', 'pop')">open</button>
          <div class=card id=outer><span class=title>outer</span></div>
          <iframe id=f src="/frame"></iframe>
          <select id=s><option>A</option><option>B</option></select>
        HTML
      end
      [200, {'content-type' => 'text/html'}, [body]]
    }
  }

  def session_at_page
    simulated_session(app).tap {|s| s.visit '/' }
  end

  describe 'evaluate_async_script' do
    it 'raises what the script throws as it runs, as evaluate_script does' do
      session = session_at_page
      expect { session.evaluate_async_script('throw new Error("boom")') }.to raise_error(/boom/)
      expect { session.evaluate_async_script('undefinedFn(); arguments[0](1)') }.to raise_error(/undefinedFn/)
    end

    it 'hands the script the elements nested in its arguments, as evaluate_script does' do
      session = session_at_page
      outer = session.find(:css, '#outer')
      got = session.evaluate_async_script(
        'arguments[2]([arguments[0][0].id, arguments[1].target.id])', [outer.native], {target: outer.native}
      )
      expect(got).to eq(%w[outer outer])
    end
  end

  describe 'close_window' do
    it "refuses the primary window, in the words Capybara's Selenium driver refuses it in" do
      session = session_at_page
      primary = session.current_window
      popup = session.window_opened_by { session.click_button 'open' }
      session.switch_to_window(popup)
      expect { primary.close }.to raise_error(ArgumentError, 'Not allowed to close the primary window')
      expect(session.windows.size).to eq(2)
    end

    it 'raises for a handle that names no window of the session' do
      session = session_at_page
      expect { session.driver.close_window('no-such-window') }.to raise_error(Capybara::WindowError)
    end
  end

  describe 'a node of another frame' do
    it 'is stale for a find scoped to it once its frame is left, and its tag too' do
      session = session_at_page
      card = session.within_frame('f') { session.find(:css, '.card') }
      expect { card.base.find_css('.title') }.to raise_error(Capybara::Simulated::StaleElement)
      expect { card.base.tag_name }.to raise_error(Capybara::Simulated::StaleElement)
    end

    it 'is stale for its state reads once its frame is left' do
      session = session_at_page
      option = session.within_frame('f') { session.execute_script('document.body.innerHTML = "<select><option>x</option></select>"'); session.find(:css, 'option') }
      expect { option.base.selected? }.to raise_error(Capybara::Simulated::StaleElement)
      expect { option.base.disabled? }.to raise_error(Capybara::Simulated::StaleElement)
    end
  end

  it 'raises a stale element for an option whose select the action\'s own tick replaced' do
    session = session_at_page
    option = session.find(:css, '#s option', text: 'B').base
    session.execute_script(<<~JS)
      setTimeout(() => { document.getElementById('s').outerHTML = '<select id=s><option>A</option><option>B</option></select>'; }, 0);
    JS
    expect { option.select_option }.to raise_error(Capybara::Simulated::StaleElement)
    # …and Capybara's own `select`, which finds again, picks it in the live one.
    session.select 'B', from: 's'
    expect(session.find(:css, '#s').value).to eq('B')
  end

  it "grants a window.open pop-up's page permissions, as its opener's" do
    session = session_at_page
    popup = session.window_opened_by { session.click_button 'open' }
    session.switch_to_window(popup)
    expect(session.driver.current_browser).to be_a(Capybara::Simulated::RealmWindow)
    session.driver.grant_permissions('clipboard-read')
    state = session.evaluate_async_script(
      "navigator.permissions.query({name: 'clipboard-read'}).then((s) => arguments[0](s.state))"
    )
    expect(state).to eq('granted')
    session.driver.clear_permissions
    session.driver.with_playwright_page do |pw|
      pw.context.add_cookies([{url: pw.url, name: 'k', value: 'v'}])
      expect(pw.context.cookies.map {|c| c['name'] }).to include('k')
    end
  end

  describe 'with_playwright_page' do
    it "evaluates as Playwright's page.evaluate does: a function by its value, called with its arg, its promise awaited" do
      session = session_at_page
      session.driver.with_playwright_page do |pw|
        expect(pw.evaluate('(n) => n * 2', arg: 21)).to eq(42)
        expect(pw.evaluate('function () { return document.title }')).to eq('main')
        expect(pw.evaluate('document.title')).to eq('main')
        expect(pw.evaluate('(() => 1)()')).to eq(1)
        expect(pw.evaluate('async () => 3')).to eq(3)
        expect(pw.evaluate('() => document.getElementById("s")')).to be_a(Capybara::Simulated::Node)
        expect { pw.evaluate('async () => { throw new Error("nope") }') }.to raise_error(RustyRacer::RuntimeError, /nope/)
        expect(pw.eval_on_selector('#s', '(s, v) => s.options[v].text', arg: 1)).to eq('B')
        session.execute_script('window.n = 0')
        expect { pw.evaluate("(() => { window.n++; JSON.parse('bad') })()") }.to raise_error(RustyRacer::RuntimeError)
        expect(session.evaluate_script('window.n')).to eq(1)
      end
    end

    it "hands the page's console lines, uncaught errors and dialogs to its listeners until the session's reset" do
      session = session_at_page
      lines, errors, dialogs = [], [], []
      session.driver.with_playwright_page do |pw|
        pw.on('console', ->(msg) { lines << [msg.type, msg.text] })
        pw.on('pageerror', ->(error) { errors << [error.name, error.message] })
        pw.on('dialog', lambda {|dialog|
          dialogs << [dialog.type, dialog.message]
          dialog.dismiss
        })
      end
      session.execute_script(<<~JS)
        console.warn('careful', 1);
        setTimeout(() => { throw new TypeError('boom') });
        window.answer = confirm('sure?');
      JS
      session.evaluate_script('1') # (…a step, for the timer's throw)
      expect(lines).to include(['warning', 'careful 1'])
      expect(errors).to eq([%w[TypeError boom]])
      expect(dialogs).to eq([['confirm', 'sure?']])
      expect(session.evaluate_script('window.answer')).to be(false)

      session.reset!
      session.visit '/'
      session.execute_script("console.log('after')")
      expect(lines.map(&:last)).not_to include('after')
    end

    it "hands its listeners the console of the next document and of a frame's, with no trace running" do
      prev = ENV['CSIM_TRACE']
      ENV['CSIM_TRACE'] = 'off'
      session = session_at_page
      lines = []
      session.driver.with_playwright_page {|pw| pw.on('console', ->(msg) { lines << msg.text }) }
      session.visit '/'
      session.execute_script(<<~JS)
        console.log('page');
        const f = document.createElement('iframe');
        f.srcdoc = '<script>console.log("frame")<\\/script>';
        document.body.append(f);
      JS
      session.evaluate_script('1') # (…a step, for the frame's load)
      expect(lines).to include('page', 'frame')
    ensure
      prev.nil? ? ENV.delete('CSIM_TRACE') : ENV['CSIM_TRACE'] = prev
    end

    it "begins the next document's Date at the time its clock was installed at" do
      session = session_at_page
      session.driver.with_playwright_page {|pw| pw.clock.install(time: Time.utc(2025, 6, 5, 22)) }
      session.visit '/'
      expect(session.evaluate_script('new Date().getUTCFullYear()')).to eq(2025)
      session.reset!
      session.visit '/'
      expect(session.evaluate_script('new Date().getUTCFullYear()')).to eq(Time.now.utc.year)
    end

    it 'hands back the download the block began' do
      was = ENV.fetch('CSIM_DOWNLOADS_DIR', nil)
      Dir.mktmpdir do |dir|
        ENV['CSIM_DOWNLOADS_DIR'] = dir
        session = session_at_page
        session.driver.with_playwright_page do |pw|
          download = pw.expect_download do
            session.execute_script(<<~JS)
              const a = document.createElement('a');
              a.href = 'data:text/plain,hi'; a.download = 'hi.txt';
              document.body.append(a); a.click();
            JS
          end
          expect(download.suggested_filename).to eq('hi.txt')
          expect(File.read(download.path)).to eq('hi')
          expect { pw.expect_download(timeout: 100) {} }.to raise_error(Capybara::ExpectationNotMet)
        end
      end
    ensure
      ENV['CSIM_DOWNLOADS_DIR'] = was
    end

    it 'takes what it only arms, and raises for what it does not model' do
      session = session_at_page
      session.driver.with_playwright_page do |pw|
        expect(pw.route('**/*', ->(_) {})).to be_nil
        expect(pw.viewport_size).to eq(width: session.driver.current_browser.viewport_width,
                                       height: session.driver.current_browser.viewport_height)
        expect { pw.keyboard }.to raise_error(Capybara::NotSupportedByDriverError, /Page#keyboard/)
        expect { pw.clock.fast_forward(1000) }.to raise_error(Capybara::NotSupportedByDriverError, /Clock#fast_forward/)
        expect { pw.on('request', ->(_) {}) }.to raise_error(Capybara::NotSupportedByDriverError, /"request"/)
        expect(pw).not_to respond_to(:wait_for_selector)
      end
    end
  end
end

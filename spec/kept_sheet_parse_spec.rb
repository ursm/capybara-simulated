# frozen_string_literal: true

require 'capybara/simulated'
require 'rack'
require_relative 'support/session_teardown'

# A realm keeps a parse per sheet text across its pages (sheets.rs `parsed`). A sheet whose `@import`s were fetched is
# kept once they have landed; a later page's sheet of that text fetches them again and is that parse only where each
# answers as it did. A `<style>` whose text reads no URL shares one parse whatever its document's URL — and CSSOM's
# copy of it resolves against its own.
RSpec.describe 'Kept sheet parses across pages' do
  let(:requests) { Hash.new(0) }
  let(:dep_css) { ['p { background-color: rgb(0, 255, 0) }'] }

  let(:app) {
    requests = self.requests
    dep_css = self.dep_css
    page = <<~HTML
      <!DOCTYPE html><html><head><meta charset="utf-8">
      <link rel="stylesheet" href="/main.css" onload="window.loaded = (window.loaded || 0) + 1">
      <style>p { border-left-style: solid }</style>
      </head><body><p id="p">x</p></body></html>
    HTML
    lambda {|env|
      path = Rack::Request.new(env).path_info
      requests[path] += 1
      case path
      when '/main.css' then [200, {'content-type' => 'text/css'}, ["@import 'dep.css';\np { color: rgb(255, 0, 0) }"]]
      when '/dep.css' then [200, {'content-type' => 'text/css'}, [dep_css.first]]
      when %r{\A/(one|two|three)/\z} then [200, {'content-type' => 'text/html'}, [page]]
      else [404, {'content-type' => 'text/plain'}, ['nope']]
      end
    }
  }

  def styles(session)
    JSON.parse(session.evaluate_script(<<~JS))
      JSON.stringify((() => {
        const s = getComputedStyle(document.getElementById('p'));
        return { color: s.color, background: s.backgroundColor, border: s.borderLeftStyle, loaded: window.loaded || 0 };
      })())
    JS
  end

  it "applies a kept parse's imports on every page, fetching them again each time" do
    session = simulated_session(app)
    %w[/one/ /two/ /three/].each_with_index do |path, i|
      session.visit path
      expect(styles(session)).to eq('color' => 'rgb(255, 0, 0)', 'background' => 'rgb(0, 255, 0)', 'border' => 'solid', 'loaded' => 1)
      expect(requests['/dep.css']).to eq(i + 1)
    end
  end

  it 'takes what an import answers now where it answers otherwise than the kept parse had it' do
    session = simulated_session(app)
    session.visit '/one/'
    expect(styles(session)['background']).to eq('rgb(0, 255, 0)')
    dep_css[0] = 'p { background-color: rgb(0, 0, 255) }'
    session.visit '/two/'
    expect(styles(session)).to include('color' => 'rgb(255, 0, 0)', 'background' => 'rgb(0, 0, 255)')
    dep_css[0] = 'p { background-color: rgb(0, 255, 0) }'
    session.visit '/three/'
    expect(styles(session)['background']).to eq('rgb(0, 255, 0)')
  end

  it "keeps a page's CSSOM edit of an imported sheet that page's own" do
    session = simulated_session(app)
    session.visit '/one/'
    session.visit '/two/'
    session.execute_script(<<~JS)
      document.styleSheets[0].cssRules[0].styleSheet.cssRules[0].style.backgroundColor = 'rgb(255, 192, 203)';
    JS
    expect(styles(session)['background']).to eq('rgb(255, 192, 203)')
    session.visit '/three/'
    expect(styles(session)['background']).to eq('rgb(0, 255, 0)')
  end

  it "resolves a URL CSSOM writes into a shared <style> against that page's own URL" do
    session = simulated_session(app)
    session.visit '/one/'
    session.visit '/two/'
    image = session.evaluate_script(<<~JS)
      (() => {
        document.styleSheets[1].insertRule('p { background-image: url(x.png) }', 1);
        return getComputedStyle(document.getElementById('p')).backgroundImage;
      })()
    JS
    expect(image).to end_with('/two/x.png")')
  end

  # The import answering otherwise asks for one of its own, which lands a load task later — in place, in the rules of a
  # sheet that still shares the kept parse's: in the copy where CSSOM reached the sheet first, and never under rules
  # cached for that sheet before it landed.
  context 'where an import that answers otherwise asks for an import of its own' do
    let(:app) {
      dep_css = self.dep_css
      lambda {|env|
        request = Rack::Request.new(env)
        case request.path_info
        when '/main.css' then [200, {'content-type' => 'text/css'}, ["@import 'dep.css';\np { color: rgb(255, 0, 0) }"]]
        when '/dep.css' then [200, {'content-type' => 'text/css'}, [dep_css.first]]
        when '/deep.css'
          sleep 0.3
          [200, {'content-type' => 'text/css'}, ['p { border-left-style: dotted }']]
        when %r{\A/(one|two)/\z} then [200, {'content-type' => 'text/html'}, [page_running(request.params['script'])]]
        else [404, {'content-type' => 'text/plain'}, ['nope']]
        end
      }
    }

    # A page that links /main.css from a script and runs the script `name` (`scripts`) every 5 ms on `read()`, the `<p>`'s colours, until
    # it returns true.
    def page_running(name)
      <<~HTML
        <!DOCTYPE html><html><head><meta charset="utf-8">
        <script>
          document.head.append(Object.assign(document.createElement('link'), { rel: 'stylesheet', href: '/main.css' }));
          window.steps = [];
          const read = () => { const s = getComputedStyle(document.getElementById('p')); return s.backgroundColor + '|' + s.borderLeftStyle; };
          const step = () => { if (!document.getElementById('p') || !(#{scripts.fetch(name, 'true')})) setTimeout(step, 5); };
          setTimeout(step, 5);
        </script>
        </head><body><p id="p">x</p></body></html>
      HTML
    end

    def scripts
      {
        'own' => "read() === 'rgb(0, 0, 255)|none' && document.styleSheets[0].cssRules.length > 0",

        'sets' => <<~JS.tr("\n", ' ')
          (window.phase ||= 0) === 0 && read() === 'rgb(0, 0, 255)|none' ? (
            window.s1 = Object.assign(document.createElement('style'), { textContent: 'p { outline-style: solid }' }),
            document.head.append(s1), read(),
            window.s2 = Object.assign(document.createElement('style'), { textContent: 'p { text-decoration-line: underline }' }),
            document.head.append(s2), read(), phase = 1, false
          ) : phase === 1 && read() === 'rgb(0, 0, 255)|dotted' ? (s2.remove(), steps.push(read()), true) : false
        JS
      }
    end

    before do
      @session = simulated_session(app)
      @session.visit '/one/'
      dep_css[0] = "@import 'deep.css';\np { background-color: rgb(0, 0, 255) }"
    end

    it 'lands it in the copy CSSOM took' do
      @session.visit '/two/?script=own'
      expect(@session).to have_css('p', style: {'border-left-style' => 'dotted'})
      expect(@session.evaluate_script('document.styleSheets[0].cssRules[0].styleSheet.cssRules[0].styleSheet.cssRules.length')).to eq(1)
    end

    it 'applies it after the sheets return to a set cascaded before it landed' do
      @session.visit '/two/?script=sets'
      steps = nil
      30.times do
        steps = @session.evaluate_script('window.steps')
        break unless steps.empty?

        sleep 0.1
      end
      expect(steps).to eq(['rgb(0, 0, 255)|dotted'])
    end
  end
end

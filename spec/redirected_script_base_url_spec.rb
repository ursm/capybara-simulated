# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'
require_relative 'support/poll_until'
require_relative 'support/every_host_local'

# A classic script's base URL is its response's — a redirect's end — which what it imports resolves against and is referred
# by (HTML "fetch a classic script": "creating a classic script given …, response's URL"), its errors named by the URL its
# element asked for all the same (Chrome 159, Firefox 162). One of another origin, whose errors are muted, has none: its
# relative imports are refused (HTML "creating a classic script": "If mutedErrors is true, then set baseURL to
# about:blank"; Chrome — Firefox resolves them against its response's).
RSpec.describe "a redirected classic script's base URL" do
  include PollUntil

  let(:app) {
    script = <<~JS
      (() => {
        const key = document.currentScript.id, at = (m) => got[key] = m.default, no = (e) => got[key] = e.name;
        const stack = new Error().stack.match(/\\/[a-z]+\\/[a-z]+\\.js/)[0];
        stacks.push(stack);
        import('./m.js').then(at, no);
        new Function('done', "import('./m.js?fn').then(done)")((m) => { got[key + ' fn'] = m.default; });
        setTimeout("import('./m.js?timer').then((m) => { got['" + key + " timer'] = m.default; })", 0);
      })();
    JS
    muted = "import('./m.js').then(() => got.muted = 'ran', (e) => got.muted = e.name)"
    lambda {|env|
      path, query = env.values_at('PATH_INFO', 'QUERY_STRING')
      referrer    = env['HTTP_REFERER'].to_s.delete_prefix("http://#{env['HTTP_HOST']}")
      asked       = [path, query].reject(&:empty?).join('?')
      headers     = {'content-type' => 'text/javascript', 'access-control-allow-origin' => '*'}
      case path
      when '/from/script.js' then [302, {'location' => '/to/script.js', 'access-control-allow-origin' => '*'}, []]
      when '/to/script.js'   then [200, headers, [script]]
      when '/muted.js'       then [200, headers, [muted]]
      when %r{/m\.js\z}      then [200, headers, ["export default #{"#{asked} from #{referrer}".to_json}"]]
      else
        html = <<~HTML
          <!DOCTYPE html><meta charset="utf-8">
          <script>got = {}; stacks = []</script>
          <script id="parsed" src="/from/script.js"></script>
          <script id="deferred" src="/from/script.js" defer></script>
          <script id="origin" src="/from/script.js" referrerpolicy="origin"></script>
          <script src="http://other.example.test/muted.js"></script>
          <script>
            const made = document.createElement('script');
            made.id = 'made';
            made.src = '/from/script.js';
            document.head.append(made);
          </script>
        HTML
        [200, {'content-type' => 'text/html'}, [html]]
      end
    }
  }

  it 'is what its imports resolve against and are referred by', :every_host_local do
    session = simulated_session(app)
    session.visit '/'
    poll_until { session.evaluate_script('Object.keys(got).length') == 13 }
    got = session.evaluate_script('got')
    %w[parsed deferred made].each do |key|
      expect(got[key]).to eq('/to/m.js from /to/script.js')
      expect(got["#{key} fn"]).to eq('/to/m.js?fn from /to/script.js')
      expect(got["#{key} timer"]).to eq('/to/m.js?timer from /to/script.js')
    end
    expect(got['muted']).to eq('TypeError')
    expect(session.evaluate_script('stacks')).to eq(['/from/script.js'] * 4)
  end
end

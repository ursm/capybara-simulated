# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'
require_relative 'support/poll_until'

# What a worker makes of the response each of its scripts comes in (HTML "fetch a classic worker script", "fetch a single
# module script"): its MIME type JavaScript's or none of its script run, its bytes UTF-8 whatever its byte-order mark or its
# charset says, and, a module's, its `Referrer-Policy` what the modules it imports are fetched under. Each is what Chrome 159
# and Firefox 162 do, but where the two part, and the text stands: Chrome runs a classic worker's script of any type (but
# under `nosniff`), and decodes a worker's own script by its byte-order mark and its charset; Firefox leaves a module's
# `Referrer-Policy` out.
RSpec.describe "the response of a worker's script" do
  include PollUntil

  let(:echo) { "postMessage('é'.length)" }

  def app
    lambda {|env|
      path, query = env.values_at('PATH_INFO', 'QUERY_STRING')
      asked       = Rack::Utils.parse_query(query)
      referrer    = env['HTTP_REFERER'].to_s.sub(%r{\Ahttps?://[^/]+}, '')
      headers     = {'content-type' => 'text/javascript'}
      case path
      when '/typed.js'
        [200, {'content-type' => asked['type'], 'x-content-type-options' => asked['sniff']}.compact, [echo]]
      when '/encoded.js'
        [200, {'content-type' => 'text/javascript;charset=iso-8859-1'}, [encoded(echo, asked['as'])]]
      when '/imports.js'
        [200, headers, ["import length from '/module.js?#{query}'; postMessage(length)"]]
      when '/module.js'
        [200, headers, [encoded("export default 'é'.length", asked['as'])]]
      when '/graph.js'
        [200, headers, ["import told from '/deep/named.js'; import plain from '/referrer.js?plain'; postMessage([...told, plain])"]]
      when '/deep/named.js'
        body = "import own from '/referrer.js?own'; const { default: later } = await import('/referrer.js?later'); export default [own, later]"
        [200, headers.merge('referrer-policy' => 'origin'), [body]]
      when '/referrer.js'
        [200, headers, ["export default #{referrer.to_json}"]]
      else
        [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><meta charset="utf-8"><body>page']]
      end
    }
  end

  def encoded(source, as)
    case as
    when 'utf-8'  then "\xEF\xBB\xBF".b + source.b
    when 'utf-16' then "\xFF\xFE".b + source.encode('UTF-16LE').b
    else source.b
    end
  end

  # What a worker of each of `scripts`, `[URL, type]` — a `blob:` or a `data:` URL's content type its URL — answers.
  def answers(*scripts)
    session = simulated_session(app)
    session.visit '/'
    session.execute_script(<<~JS, scripts)
      told = [];
      arguments[0].forEach(([url, type, content], i) => {
        if (url === 'blob:') url = URL.createObjectURL(new Blob([content], {type}));
        const worker = new Worker(url, {type: scriptType(url, type)});
        worker.onmessage = (e) => { told[i] = e.data; };
        worker.onerror = (e) => { e.preventDefault(); told[i] = 'error'; };
      });
      function scriptType(url, type) { return type === 'classic' ? type : 'module'; }
    JS
    poll_until { session.evaluate_script('told.filter(() => true).length') == scripts.count {|_, _, content| content != '' } }
    session.evaluate_script('told')
  end

  it 'is of a JavaScript MIME type, a classic one\'s and a module\'s' do
    types = ['text/javascript', 'text/plain', 'application/json', nil]
    urls  = types.map {|type| "/typed.js?#{Rack::Utils.build_query({type: type}.compact)}" }
    expect(answers(*urls.flat_map {|url| [[url, 'classic'], [url, 'module']] })).to eq([1, 1] + ['error'] * 6)
    expect(answers(['/typed.js?type=text/plain&sniff=nosniff', 'classic'], ['/typed.js?type=text/javascript&sniff=nosniff', 'classic'])).to eq(['error', 1])
  end

  it 'is of a JavaScript MIME type where a module is a blob\'s or a data: URL\'s' do
    scripts = ['text/javascript', 'text/plain', ''].flat_map {|type| [['blob:', type, echo], ["data:#{type},postMessage(1)", 'module']] }
    expect(answers(*scripts)).to eq([1, 1] + ['error'] * 4)
  end

  it 'is none where its URL is no data: URL, and may be empty' do
    expect(answers(['data:text/javascript', 'classic'], ['data:text/javascript', 'module'], ['blob:', 'text/javascript', ''], ['data:text/javascript,postMessage(1)', 'classic'])).to eq(['error', 'error', nil, 1])
  end

  it 'is read as UTF-8 whatever its byte-order mark says' do
    scripts = ['', 'utf-8', 'utf-16'].flat_map {|as| [["/encoded.js?as=#{as}", 'classic'], ["/encoded.js?as=#{as}", 'module'], ["/imports.js?as=#{as}", 'module']] }
    expect(answers(*scripts)).to eq([1] * 6 + ['error'] * 3)
  end

  it 'has the modules a module imports fetched under its referrer policy' do
    expect(answers(['/graph.js', 'module'])).to eq([['/', '/', '/graph.js']])
  end

  # (…HTML "fetch a single module script": those that wait on a URL's fetch have its one answer, and a later one asks again)
  it 'asks once for a module several imports wait on, which fails for each' do
    asked   = 0
    session = simulated_session(lambda {|env|
      case env['PATH_INFO']
      when '/none.js'
        asked += 1
        [404, {'content-type' => 'text/javascript'}, ['']]
      when '/worker.js'
        [200, {'content-type' => 'text/javascript'}, [<<~JS]]
          const all = () => Promise.all([1, 2, 3].map(() => import('/none.js').then(() => 'made', (e) => e.name)));
          all().then(async (first) => postMessage([...first, ...await all()]));
        JS
      else
        [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><meta charset=utf-8>']]
      end
    })
    session.visit '/'
    session.execute_script("new Worker('/worker.js', {type: 'module'}).onmessage = (e) => { window.told = e.data }")
    expect(poll_until { session.evaluate_script('window.told') }).to eq(['TypeError'] * 6)
    expect(asked).to eq(2)
  end
end

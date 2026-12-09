require 'capybara/simulated'
require 'tempfile'
require_relative 'support/session_teardown'

# A file `attach_file` picks inside a frame is read as one picked on the top page is: a picked File is its file on disk
# (blob_data.rs), so it is its own whichever document's element it was picked on, and whatever is picked there next.
RSpec.describe 'attach_file in a frame' do
  let(:file) {
    f = Tempfile.new(['pick', '.txt'])
    f.write('picked bytes')
    f.flush
    f
  }
  let(:other) {
    f = Tempfile.new(['other', '.txt'])
    f.write('other bytes')
    f.flush
    f
  }
  # (…the page's own input placed in its document as the frame's is in its)
  let(:app) {
    lambda do |env|
      if env['PATH_INFO'] == '/inner'
        [200, {'content-type' => 'text/html'}, ['<!doctype html><meta charset=utf-8><input type=file id=fu>']]
      else
        [200, {'content-type' => 'text/html'}, ['<!doctype html><meta charset=utf-8><input type=file id=fu><iframe src="/inner"></iframe>']]
      end
    end
  }
  let(:session) { simulated_session(app) }

  it 'reads its bytes, and a slice of them' do
    session.visit '/'
    got = session.within_frame(session.find('iframe')) do
      session.attach_file('fu', file.path)
      session.evaluate_async_script(<<~JS)
        const done = arguments[0], f = document.getElementById('fu').files[0];
        Promise.all([f.text(), f.slice(0, 6).text()]).then(done);
      JS
    end
    expect(got).to eq(['picked bytes', 'picked'])
  end

  it 'keeps its own file beside one the page picks on its own input' do
    session.visit '/'
    session.within_frame(session.find('iframe')) { session.attach_file('fu', file.path) }
    session.attach_file('fu', other.path)
    got = session.evaluate_async_script(<<~JS)
      const done = arguments[0], inner = document.querySelector('iframe').contentDocument.getElementById('fu').files[0];
      Promise.all([inner.text(), document.getElementById('fu').files[0].text()]).then(done);
    JS
    expect(got).to eq(['picked bytes', 'other bytes'])
  end

  it 'is the file it was picked as once its input picks another' do
    session.visit '/'
    session.attach_file('fu', file.path)
    session.execute_script('window.first = document.getElementById("fu").files[0]')
    session.attach_file('fu', other.path)
    got = session.evaluate_async_script(<<~JS)
      const done = arguments[0];
      Promise.all([first.text(), first.slice(0, 6).text(), document.getElementById('fu').files[0].text()]).then(done);
    JS
    expect(got).to eq(['picked bytes', 'picked', 'other bytes'])
  end
end

# frozen_string_literal: true

require 'spec_helper'
require 'tmpdir'
require_relative 'support/wpt_runner'

# What the WPT gate takes for a crashtest, and how it judges one (WptRunner#run_crashtest): "The test passes if the load
# event is reached, and the browser finishes painting, without terminating"
# (https://web-platform-tests.org/writing-tests/crashtest.html). The gate runs every vendored one, but a rule that let
# them all through would show nowhere there.
RSpec.describe WptRunner do
  describe '.crashtest?' do
    {
      'dom/foo-crash.html'                   => true,
      'dom/foo-crash.https.html'             => true,
      'dom/foo-crash.tentative.sub.svg'      => true,
      'dom/crashtests/anything.xhtml'        => true,
      'dom/crashtests/nested/anything.html'  => true,
      'dom/foo-crash-001.html'               => false,
      'dom/crash.html'                       => false,
      'dom/crashtests.html'                  => false,
      'dom/crashtests/observable-gc.any.js'  => false,
      'dom/observable-crash.window.js'       => false
    }.each do |rel, crashtest|
      it("takes #{rel} for #{crashtest ? 'one' : 'none'}") { expect(described_class.crashtest?(rel)).to be(crashtest) }
    end

    # The name decides before the file is looked at, as in WPT's manifest: this one includes testharness.js.
    it 'runs every vendored one, and none as a harness test or a reftest' do
      rel = 'html/canvas/element/manual/wide-gamut-canvas/imagedata-no-color-settings-crash.html'
      expect(described_class.crashtest_files).to include(rel)
      expect(described_class.test_files).to include(*described_class.crashtest_files)
      expect(described_class.harness_files & described_class.crashtest_files).to be_empty
      expect(described_class.reftest_files & described_class.crashtest_files).to be_empty
    end
  end

  describe '.run' do
    # The subtests that failed of a crashtest holding `html`.
    def failing(html)
      Dir.mktmpdir do |root|
        File.write(File.join(root, 'page-crash.html'), "<!DOCTYPE html><meta charset=utf-8>#{html}")
        stub_const('WptRunner::ROOT', root)
        result = described_class.run('page-crash.html')
        expect(result).to include(completed: true)
        result[:failing]
      end
    end

    it 'passes a page that loads, whatever its scripts throw' do
      expect(failing('<p>hi</p><script>onerror = null; throw new Error("no crash")</script>')).to eq([])
    end

    it 'fails a page still loading after its frame budget' do
      expect(failing('<script>addEventListener("DOMContentLoaded", () => setTimeout(() => { document.open(); document.write("more"); }))</script>'))
        .to eq(['[crashtest] never loaded'])
    end

    it 'waits for the root to drop test-wait' do
      expect(failing('<script>document.documentElement.className = "a test-wait"; setTimeout(() => { document.documentElement.className = "a"; }, 500)</script>'))
        .to eq([])
      expect(failing('<script>document.documentElement.className = "test-wait"</script>')).to eq(['[crashtest] never dropped test-wait'])
    end

    # …told by a `TestRendered` event, once, that what it holds has been rendered (wptrunner's test-wait.js): one that
    # bubbles, after `load` and two animation frames.
    it 'tells a page that waits when it has been rendered' do
      page = <<~HTML
        <script>
          const root = document.documentElement, seen = [];
          let frames = 0;
          root.className = 'test-wait';
          onload = () => { const count = () => { frames++; requestAnimationFrame(count); }; requestAnimationFrame(count); };
          document.addEventListener('TestRendered', (e) => { seen.push(e.target === root && frames >= 2); });
          setTimeout(() => { if (seen.join() === 'true') root.className = ''; }, 1000);
        </script>
      HTML
      expect(failing(page)).to eq([])
    end

    it 'fails a page an engine panicked in, or the walk declined' do
      allow(Capybara::Simulated::Native).to receive(:panics).and_return(3, 4)
      expect(failing('<p>hi</p>')).to eq(['[crashtest] engine panicked'])
      allow(Capybara::Simulated::Native).to receive(:panics).and_return(4)
      allow(LayoutDeclines).to receive(:of).and_return('{"display":1}')
      expect(failing('<p>hi</p>')).to eq(['[crashtest] layout declined'])
    end

    it 'has no verdict on a page the driver raised at, or that was not served' do
      Dir.mktmpdir do |root|
        stub_const('WptRunner::ROOT', root)
        expect(described_class.run('page-crash.html')).to include(completed: false, error: 'answered 404')
        File.write(File.join(root, 'page-crash.html'), '<!DOCTYPE html>')
        allow(described_class).to receive(:painted).and_raise('no rendering')
        expect(described_class.run('page-crash.html')).to include(completed: false, error: 'no rendering')
      end
    end
  end
end

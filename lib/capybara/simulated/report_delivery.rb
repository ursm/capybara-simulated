# frozen_string_literal: true

module Capybara
  module Simulated
    # The reports a window's pages and workers send — a Content Security Policy violation's, to its `report-uri` or its
    # `report-to`'s endpoint (reporting.rs) — on their way to the app: each request made as any is (`send`,
    # Browser#rack_fetch_request: the app's hosts' answered by it, any other's by none), one after another on one thread
    # of the window's (`spawn`, Browser#spawn_app_request_thread), begun as a report is there to be sent and over with the
    # last. No page's step, no settle and no find waits for one, as in a browser: a controller that is slow to take a report
    # holds nothing but the next report — and the session's reset, as any request of the app's under way does, whose budget
    # bounds it.
    class ReportDelivery
      # A report on its way: its request, its body, when it was made and the worker whose thread made it (nil a page's).
      Report = Struct.new(:request, :body, :at, :worker_record) do
        def endpoint = request['endpoint']
        def age      = ((Process.clock_gettime(Process::CLOCK_MONOTONIC) - at) * 1000).round
      end

      def initialize(spawn:, send:)
        @spawn  = spawn
        @send   = send
        @lock   = Mutex.new
        @queue  = []
        @gone   = {}   # the endpoints that answered 410, by number: sent no more
        @thread = nil
        @closed = false
      end

      def push(request, body)
        report = Report.new(request, body, Process.clock_gettime(Process::CLOCK_MONOTONIC), Thread.current[:csim_worker_record])
        @lock.synchronize do
          next if @closed || @gone[report.endpoint]

          @queue << report
          @thread ||= @spawn.call { deliver }
        end
        nil
      end

      # …those queued now sent, waited for `timeout` seconds at most: what a test that asks its app for them needs first.
      def await(timeout) = @lock.synchronize { @thread }&.join(timeout)

      # The session over: what is queued still sent, if the thread is given the time — nothing queued any more. …and the next
      # one's begun: what was not sent let go, and a thread the reset gave up on with it — its report the last it sends.
      def close = @lock.synchronize { @closed = true }
      def open
        @lock.synchronize do
          @queue.clear
          @gone.clear
          @thread = nil
          @closed = false
        end
      end

      private

      def deliver
        while (batch = take)
          first    = batch.first
          Thread.current[:csim_worker_record] = first.worker_record
          response = begin
            @send.call(first.request, body_of(batch))
          rescue StandardError
            nil
          end
          # (…"Remove Endpoint": Reporting §3.5.2)
          @lock.synchronize { @gone[first.endpoint] = true if current? } if first.endpoint && response && response['status'].to_i == 410
        end
      ensure
        # (…ended by what the app did to it too — an exception of no StandardError, a `Thread.exit` — the next report
        # another's to send)
        @lock.synchronize { @thread = nil if current? }
      end
      def current? = @thread.equal?(Thread.current)

      # The next request's reports: a `report-uri`'s one, an endpoint's all that wait for it. None left ends the thread, a
      # report after it another's; so does the session it was of over.
      def take
        @lock.synchronize do
          next unless current?

          first = @queue.shift
          next (@thread = nil) unless first
          next [first] unless first.endpoint

          same, @queue = @queue.partition {|report| report.endpoint == first.endpoint }
          [first, *same]
        end
      end

      # (…an endpoint's each with its age as it is sent: Reporting §2.4)
      def body_of(batch)
        return batch.first.body unless batch.first.endpoint

        "[#{batch.map {|report| report.body.sub('{', "{\"age\":#{report.age},") }.join(',')}]"
      end
    end
  end
end

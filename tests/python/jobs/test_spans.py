"""Platform 5.5, 6.6 (X-1410): with tracing on, each attempt of a run is an `INTERNAL` span named `job` and the job's
name, with its name, attempt and trigger, a child of the span that enqueued it; a schedule's run starts a trace of its
own; a failure sets the span's error; the run's record carries its trace. fortis_runtime::jobs puts the span in the
same place (`Runner::attempt`)."""
import json
import unittest
from unittest.mock import patch

import support  # noqa: F401  (the repository on the import path)
from interpreter import jobs, records, tracing


class Spans(unittest.TestCase):
    def test_a_run_is_a_child_of_the_span_that_enqueued_it_and_its_record_carries_the_trace(self):
        config = tracing.Config.read("App", {"OTEL_EXPORTER_OTLP_ENDPOINT": "http://localhost:1"})
        sent = []
        processor = tracing.Processor(config, sender=lambda body, timeout: sent.append(json.loads(body)))
        written = []
        emit = lambda r: written.append(records.job(r.name, r.trigger, r.outcome, r.run, r.attempt, r.duration_ns, r.code, r.retry_ns)) or r
        with patch.object(tracing, "_processor", processor):
            core = jobs.Core([jobs.Spec("m.Shop.send"), jobs.Spec("m.Shop.tick", "schedule", every_ns=60_000_000_000)], 0)
            driver = jobs.Driver(core, 0)
            request = tracing.start("POST /orders", 2, {})
            driver.enqueue(0, "1", tracing.capture())
            tracing.finish(request)
            driver.run_jobs(lambda run: ("mail.refused", False), emit)
            driver.advance(60_000_000_000, lambda run: (None, False), emit)
        processor.flush(1)
        spans = [s for batch in sent for s in batch["resourceSpans"][0]["scopeSpans"][0]["spans"]]
        server, job, tick = (next(s for s in spans if s["name"] == n) for n in ("POST /orders", "job m.Shop.send", "job m.Shop.tick"))
        self.assertEqual((job["kind"], job["traceId"], job["parentSpanId"]), (1, server["traceId"], server["spanId"]))
        attrs = {a["key"]: a["value"] for a in job["attributes"]}
        self.assertEqual(attrs["fortis.job.name"], {"stringValue": "m.Shop.send"})
        self.assertEqual(attrs["fortis.job.trigger"], {"stringValue": "queue"})
        self.assertEqual(attrs["error.type"], {"stringValue": "mail.refused"})
        self.assertEqual(job["status"], {"code": 2})
        self.assertNotIn("parentSpanId", tick)
        self.assertNotEqual(tick["traceId"], server["traceId"])
        self.assertEqual([w["trace"] for w in written], [job["traceId"], tick["traceId"]])


if __name__ == "__main__":
    unittest.main()

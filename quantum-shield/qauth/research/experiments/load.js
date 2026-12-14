// k6 load driver for the QAuth research harness. Each iteration sends one
// pre-signed request (single-use proof) from REQUESTS_FILE; nothing is
// signed inside k6. Every request must be authorised (status 200).
import http from "k6/http";
import exec from "k6/execution";
import { check } from "k6";
import { SharedArray } from "k6/data";

const requests = new SharedArray("requests", () => JSON.parse(open(__ENV.REQUESTS_FILE)));

export const options = {
  scenarios: {
    run: {
      executor: "shared-iterations",
      vus: Number(__ENV.VUS || 16),
      iterations: requests.length,
      maxDuration: "50s",
    },
  },
  summaryTrendStats: ["min", "med", "avg", "p(90)", "p(95)", "p(99)", "max"],
  thresholds: { checks: ["rate==1.0"] },
};

export default function () {
  const r = requests[exec.scenario.iterationInTest];
  const url = __ENV.BASE + r.path;
  const res = r.body === null
    ? http.get(url, { headers: r.headers })
    : http.post(url, r.body, { headers: r.headers });
  check(res, { authorized: (x) => x.status === 200 });
}

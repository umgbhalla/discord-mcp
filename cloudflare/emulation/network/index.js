// Wrap the locally built Worker without adding a probe to the deployment entry point.
import App from "./build/index.js";
export * from "./build/index.js";

export default class extends App {
  fetch(request) {
    if (new URL(request.url).pathname === "/network/gateway") {
      return this.env.NETWORK_PROBE.getByName("fixture").fetch(request);
    }
    return super.fetch(request);
  }
}

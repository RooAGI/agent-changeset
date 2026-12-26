# Telemetry

Agent Changeset can report its operations to an
[OpenTelemetry](https://opentelemetry.io) collector. It is off unless you
configure it:

```json
{
  "telemetry": {
    "endpoint": "http://localhost:4318",
    "headers": { "authorization": "Bearer …" },
    "serviceName": "my-app"
  }
}
```

`endpoint` is the collector's base address; reports go to `/v1/traces` below it,
as OTLP over HTTP with JSON. `serviceName` defaults to `agent-changeset`.

| Reported | Never sent |
| --- | --- |
| operation, duration, outcome | paths and file contents |
| changeset id and agent name | labels |
| number of files and conflicts | error messages, because they name files |
| error codes | |

Do not put secrets or personal data in changeset ids and agent names.

Reports are sent from a separate thread. If the collector is slow or away, they
are dropped, and your operations go on. `OTEL_*` environment variables and proxy
settings are not read.

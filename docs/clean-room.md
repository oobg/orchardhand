# Clean-room rules and sources

## Rules

- Implement from this project's specifications, [device observations](observations.md), public standards,
  official Apple documentation and user-visible behavior described in public manuals.
- Do not open, copy, translate or depend on the source, tests, commits or diffs of similar tools.
  Their issues and pull request descriptions are outside the evidence allowed for implementation.
- If you have already seen implementation details, disclose the scope privately. Give the specification
  to someone who has not seen those details and leave implementation to them.
- A specification author may consult Apple's published WebKit source. The implementer uses the specification only.
- Licensed libraries remain subject to their own [license terms](../LICENSES). Record their use separately.

## Prior exposure

These notes preserve the separation between early research and implementation. Historical reports
are unconfirmed unless supported by a device observation.

- On 2026-12-24, early work on maintaining a connection, taps, locking, text input and Korean conversion
  followed exposure to outside implementations. That work was excluded. The earlier code through
  `84289b0` predates the exposure. See the [control module record](spec/sources-control.md) for the
  independent work and its inputs.
- The [device control specification](spec/device-control.md) drew on public user documentation and historical
  issue reports. Its author saw implementation details in those materials and did not implement the feature.
  Treat issue-derived items as questions for independent verification.
- The [screen reading notes](spec/screen-reading-protocol.md#2-sources-and-certainty) distinguish historical
  source and recording reviews from observations on our iPhone. Only the latter establish device behavior here.
- The [Web Inspector specification](spec/web-inspector-protocol.md#9-sources) used Apple and WebKit material
  and a licensed library. Its author also saw third-party descriptions, excerpts and logs and was excluded
  from implementation. Treat all statements marked `reported` as unverified.
- The TLS setup used the licensed device library's source for the same connection. This part falls outside
  the independent implementation record. No library code was copied.

See also the [MCP server sources](spec/sources-server.md).

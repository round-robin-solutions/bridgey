<!-- Open this against rr/main. Leave out clipboard, message and notification content, here and in screenshots. -->

## What changes and why

<!-- Link the issue, if there is one. -->

## How you tested it

<!-- The commands you ran, and the devices and versions you tried it on. -->

## Checklist

- [ ] A bug fix has a test that fails without it.
- [ ] A protocol change only adds to v1, is described in `docs/protocol.md`, and `python3 protocol/tools/v1_freeze.py --check` passes.
- [ ] A change to stored data has a migration and a test that loads the old format.
- [ ] New permissions, or data that leaves the device, are explained above.

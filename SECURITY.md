# Security

## Report a vulnerability

To report a security problem in StarDeck, email
responsibledisclosure@cloudimperiumgames.com. Don't open a public issue
or pull request for it.

Include:

- the StarDeck version, from the Stream Deck app's plugin list;
- what an attacker can do, and the steps to reproduce it;
- any proof of concept, log or screenshot that shows it.

Don't send your telemetry passphrase, account details or other private
data. Remove them from logs before you send them.

## Scope

StarDeck runs on your PC. It connects only to the Stream Deck app and to
the game's telemetry service. By default, that service is on the same PC
(loopback). A player can choose a game on another computer instead. That
link is not encrypted: the passphrase, the telemetry and the game actions
cross the network in clear text.

Reports about the plugin, its settings, its connection to the game and
the packages that Cloud Imperium Games distributes are in scope.

To report a problem in Star Citizen itself, follow the instructions on
the Roberts Space Industries website.

# Idle session watches

A local chat needs live filesystem updates while it is viewed or its agent is working. Hiding a quiet chat, or finishing work in a hidden chat, starts a five-minute grace period. Viewing it or starting another turn cancels that deadline. A hidden chat awaiting user input counts as quiet. Closing or archiving releases subscriptions immediately.

The desktop owns an explicit Awake / CoolingDown(deadline) / Idle lifecycle. Schedule the earliest outstanding deadline with the platform clock. On idle, release the chat’s checkout and open-file subscriptions. Shared watches survive until their last consumer releases them. A visible Projects row may display the last known branch and PR/MR without holding a watch.

Waking reconciles the checkout snapshot and open-file subscriptions and refreshes visible contents. Subsequent checkout and forge updates follow Git events. Session and harness event delivery continues throughout sleep so background work can wake a chat.

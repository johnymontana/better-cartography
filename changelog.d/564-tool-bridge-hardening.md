- Harden the agent tool bridge: a run's engine calls are serialised on its own serial queue so two
  same-turn edits both commit and the agent's revision never moves back; null optionals inside
  `oneOf`/`anyOf` union branches are removed before invoke; the next turn presents exactly the
  tools `switch_phase` promised; every closing tag in fenced data and outcome lines is defused;
  one row's schema can no longer fail the bridge (#564).

# Visual fixture and reviewed baselines

`visual-demo.json` contains only synthetic demo data. The visual smoke cases fix
the clock, the America/New_York timezone, the size of the window and the fonts
(`fixed.ts`). Every API read is intercepted; unknown reads and all writes fail the
case. `look.spec.ts` uses the same data and lets the instance answer what is not
recorded, because it compares nothing.
The separate render cases still exercise the actual candidate API and hydration.

The baselines are taken on the build machine, where three runs of one commit gave the
same pictures. 50 pixels of a picture may differ, and each is looked at before it is
committed. Screenshot updates are disabled in the acceptance and pre-deployment gates.

Visual approval does not waive accessibility or interaction checks. The same
review found 4.25:1 contrast in scheduled zone pills; a separate stylesheet fix
lifts the text above its tinted background, and axe remains a required gate.

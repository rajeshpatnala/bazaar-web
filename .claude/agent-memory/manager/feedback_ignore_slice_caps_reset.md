---
name: ignore-slice-caps-reset
description: Owner said to ignore resetting risky_slice_max_lines (300) and max_slice_changed_lines (400); don't remind
metadata:
  type: feedback
---

Owner (2026-12-24): "its fine you ignore these settings". Don't list the reset of risky_slice_max_lines/max_slice_changed_lines as a pending owner action.

**Why:** owner accepts the current larger values.
**How to apply:** drop it from status summaries and owner-action reminders.

import { useState } from "react";
import type { TimelineLength } from "./timeline";

export function useBarWorkspace() {
  const [timelineLength, setTimelineLength] = useState<TimelineLength>(16);
  return { timelineLength, setTimelineLength };
}

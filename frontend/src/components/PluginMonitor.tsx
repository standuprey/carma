interface PluginMonitorProps {
  label: string;
}

export default function PluginMonitor({ label }: PluginMonitorProps) {
  return (
    <div className="plugin-control monitor-control" role="img" aria-label={`${label} monitor`}>
      <svg viewBox="0 0 120 48" preserveAspectRatio="none" aria-hidden="true">
        <path
          className="monitor-wave"
          d="M0 24 L8 18 L16 30 L24 12 L32 34 L40 20 L48 28 L56 10 L64 36 L72 18 L80 28 L88 14 L96 32 L104 20 L112 26 L120 24"
        />
      </svg>
      <span className="monitor-label" title={label}>{label}</span>
    </div>
  );
}

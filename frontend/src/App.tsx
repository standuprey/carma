import CarmaMark from "./CarmaMark";

export default function App() {
  return (
    <main data-testid="app-root" className="flex items-center gap-3 p-4">
      <CarmaMark size={32} />
      <span>carma</span>
    </main>
  );
}

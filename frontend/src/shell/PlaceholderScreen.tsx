interface PlaceholderScreenProps {
  title: string;
  description: string;
}

export default function PlaceholderScreen({ title, description }: PlaceholderScreenProps) {
  return (
    <main className="screen-placeholder" aria-label={`${title} screen`}>
      <div className="placeholder">
        <h1>{title}</h1>
        <p>{description}</p>
      </div>
    </main>
  );
}

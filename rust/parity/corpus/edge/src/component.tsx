import { größe } from "./unicode.ts";

export interface Props {
  title: string;
  onPick?: (id: string) => void;
}

export function Item({ title, onPick }: Props) {
  return (
    <li className="item" onClick={() => onPick?.(title)}>
      {title} — {größe()} “quoted” 😀
    </li>
  );
}

export const List = ({ items }: { items: string[] }) => (
  <ul>
    {items.map((item) => (
      <Item key={item} title={item} />
    ))}
  </ul>
);

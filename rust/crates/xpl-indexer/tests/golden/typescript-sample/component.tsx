import React, { useState, type FC, type ReactNode } from "react";
import * as UI from "./ui";
import { Button as Btn, icons } from "./ui";
import styles from "./component.module.css";

interface Props<T> {
  items: T[];
  render?: (item: T) => ReactNode;
  children?: ReactNode;
}

export function List<T extends { id: string }>({ items, render, children }: Props<T>) {
  const [selected, setSelected] = useState<string | null>(null);
  const onClick = (id: string) => () => setSelected(id);
  return (
    <UI.Panel title="List" className={styles.panel} {...{ selected }}>
      {items.map((item) => (
        <Row key={item.id} active={item.id === selected} onClick={onClick(item.id)}>
          {render ? render(item) : <span className="plain">{item.id}</span>}
        </Row>
      ))}
      <Btn
        kind="primary"
        disabled={!selected}
        onClick={() => {
          setSelected(null);
        }}
        a="1"
        b="2"
        c="3"
        d="4"
        e="5"
        f="6"
      >
        Clear
      </Btn>
      <icons.Close size={12} />
      <UI.Deep.Nested.Thing />
      <this.Dynamic />
      <lower.Member />
      <svg:rect width="1" />
      <custom-element attr="x" />
      <>
        <React.Fragment key="k">{children}</React.Fragment>
      </>
      <Generic<string> value="x" />
      <input value={selected ?? ""} onChange={(e) => setSelected(e.target.value)} />
    </UI.Panel>
  );
}

const Row: FC<{ active: boolean; onClick(): void; children?: ReactNode }> = ({ active, onClick, children }) => (
  <li className={active ? styles.active : undefined} onClick={onClick}>
    {children}
  </li>
);

export const Memo = React.memo(function Inner({ x }: { x: number }) {
  return <b>{x}</b>;
});
export default React.forwardRef<HTMLDivElement, Props<never>>((props, ref) => <div ref={ref} />);
const generic = <T,>(x: T) => <Row active onClick={() => x} />;
class Legacy extends React.Component<Props<string>, { n: number }> {
  state = { n: 0 };
  Dynamic = Row;
  render() {
    const { n } = this.state;
    const Tag = n ? "a" : "b";
    return (
      <Tag>
        <this.Dynamic active={false} onClick={() => this.setState({ n: n + 1 })} />
        {this.props.items.length}
      </Tag>
    );
  }
}

import { h, Fragment } from "preact";
export const Widget = ({ items = [], onPick }) => {
  let count = 0;
  const pick = (i) => () => {
    count += 1;
    onPick?.(items[i], count);
  };
  return (
    <Fragment>
      {items.length ? items.map((it, i) => <Item {...it} key={i} onClick={pick(i)} />) : <Empty />}
      <Widget.Footer total={count} />
    </Fragment>
  );
};
Widget.Footer = function Footer({ total }) {
  return <footer>{total}</footer>;
};
function Item(props) {
  return <li onClick={props.onClick}>{props.label}</li>;
}
const Empty = () => <p>none</p>;
const typed = <T,>(x) => x;

export default (a: Widget) => {
  const inner = () => a;
  return inner;
};

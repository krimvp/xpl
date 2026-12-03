// A syntax error in the middle: the function below never closes its call.
export function beforeTheError(): number {
  return 1;
}

export function broken(: number {
  return beforeTheError(;
}

export class AfterTheError {
  method(): number {
    return beforeTheError();
  }
}

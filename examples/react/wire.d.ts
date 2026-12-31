// Public transport types shared by the generated clients. No React dependency.
export interface FieldError {
  path: string[];
  code: string;
  params?: unknown;
  message?: string;
}

export interface ProblemBody {
  code: string;
  errors?: FieldError[];
  title?: string;
  type?: string;
  request_id?: string;
  status?: number;
}

export class Problem<Status extends number = number> extends Error {
  constructor(status: Status, problem: ProblemBody);
  readonly status: Status;
  readonly code: string;
  readonly errors: FieldError[];
  readonly request_id?: string;
  /** Retry-After header on 429 or 503, as delay-seconds or an HTTP date. */
  readonly retry_after?: string;
}
export class SessionChanged extends Error {}
export class OutcomeUnknown extends Error {}
export class InvalidInput extends Error {
  constructor(message: string, path?: string[]);
  readonly path: string[];
}

export interface Descriptor<Method extends string, Path extends string, Status extends number> {
  readonly method: Method;
  readonly path: Path;
  readonly query: Readonly<Record<string, unknown>>;
  readonly requiredQuery?: readonly string[];
  readonly responses: Readonly<Record<Status, object | null>>;
  readonly headers?: Readonly<Record<string, string>>;
  readonly access?: "public" | "session" | "guest";
  readonly withStatus?: boolean;
  readonly conditional?: boolean;
  readonly id?: object;
  readonly org?: object;
  readonly body?: object;
}

export type Send = (path: string, init: RequestInit) => Promise<Response>;
export function connectGenerated<Call, Client>(
  client: string | Readonly<Record<keyof Client, string>>,
  bind: (call: Call) => Client,
  operations: Readonly<Record<keyof Client, Descriptor<string, string, number>>>,
  send: Send,
  token?: () => string | undefined,
): Promise<Client>;

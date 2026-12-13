export const BACKGROUND_QUEUE_NAME = 'background';

/** Builds a de-duplication id. BullMQ rejects ids that contain ":" ("Custom Id cannot contain :"). */
export function backgroundJobId(kind: string, key: string | number): string {
  return `${kind}-${key}`.replace(/:/g, '-');
}

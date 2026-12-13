import { TypesenseService } from './typesense.service';

type Internals = {
  enabled: boolean;
  jobsCollection: string;
  logger: { warn: jest.Mock };
  request: jest.Mock;
  ensureJobsSearchSynonyms(): Promise<void>;
};

function makeService(request: jest.Mock): Internals {
  return Object.create(TypesenseService.prototype, {
    enabled: { value: true },
    jobsCollection: { value: 'jobs' },
    logger: { value: { warn: jest.fn() } },
    request: { value: request },
  }) as Internals;
}

describe('TypesenseService job synonyms (Typesense 30)', () => {
  it('stores one synonym set and links it to the jobs collection', async () => {
    const request = jest.fn().mockResolvedValue({});
    await makeService(request).ensureJobsSearchSynonyms();

    const [put, patch] = request.mock.calls;
    expect(put.slice(0, 2)).toEqual(['PUT', '/synonym_sets/jobs-sk']);
    expect(put[2].items.map((i: { id: string }) => i.id)).toEqual(['sk-vyklad', 'sk-kamion', 'sk-kosenie']);
    expect(patch).toEqual(['PATCH', '/collections/jobs', { synonym_sets: ['jobs-sk'] }]);
  });

  it('does not stop the API from starting when Typesense rejects it', async () => {
    const service = makeService(jest.fn().mockRejectedValue(new Error('404')));
    await expect(service.ensureJobsSearchSynonyms()).resolves.toBeUndefined();
    expect(service.logger.warn).toHaveBeenCalledTimes(1);
  });
});

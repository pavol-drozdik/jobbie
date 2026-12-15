import { facebookGroupUrl } from './facebook-group-url.util';

describe('facebookGroupUrl', () => {
  it('builds the confirmation e-mail link', () => {
    expect(
      facebookGroupUrl({ medium: 'email', content: 'potvrdenie-inzeratu' }),
    ).toBe(
      'https://www.facebook.com/groups/brigadyjobbie?utm_source=jobbie&utm_medium=email&utm_content=potvrdenie-inzeratu',
    );
  });

  it('builds the job alert e-mail link', () => {
    expect(
      facebookGroupUrl({ medium: 'email', content: 'upozornenie-ponuky' }),
    ).toBe(
      'https://www.facebook.com/groups/brigadyjobbie?utm_source=jobbie&utm_medium=email&utm_content=upozornenie-ponuky',
    );
  });
});

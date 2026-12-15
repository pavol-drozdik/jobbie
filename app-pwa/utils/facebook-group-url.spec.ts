import { describe, expect, it } from 'vitest'
import { facebookGroupUrl } from '~/utils/facebook-group-url'

const BASE = 'https://www.facebook.com/groups/brigadyjobbie?utm_source=jobbie'

describe('facebookGroupUrl', () => {
  it.each([
    ['paticka', `${BASE}&utm_medium=web&utm_content=paticka`],
    ['po-inzerate', `${BASE}&utm_medium=web&utm_content=po-inzerate`],
    ['detail-ponuky', `${BASE}&utm_medium=web&utm_content=detail-ponuky`],
    ['po-registracii', `${BASE}&utm_medium=web&utm_content=po-registracii`],
  ] as const)('builds the web link for %s', (content, expected) => {
    expect(facebookGroupUrl({ medium: 'web', content })).toBe(expected)
  })

  it.each([
    ['potvrdenie-inzeratu', `${BASE}&utm_medium=email&utm_content=potvrdenie-inzeratu`],
    ['upozornenie-ponuky', `${BASE}&utm_medium=email&utm_content=upozornenie-ponuky`],
  ] as const)('builds the e-mail link for %s', (content, expected) => {
    expect(facebookGroupUrl({ medium: 'email', content })).toBe(expected)
  })
})

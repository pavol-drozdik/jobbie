/** Row from `GET /admin/job-listings` (published job offers). */
export type JobListingItem = {
  id: string
  title: string | null
  employer_name: string | null
  city: string | null
  location: string | null
  category: string | null
  job_type: string | null
  contract_type: string | null
  employment_types: string | null
  work_mode: string | null
  salary: string | null
  salary_min: number | null
  salary_max: number | null
  salary_type: string | null
  salary_negotiable: boolean | null
  is_urgent: boolean | null
  is_featured: boolean | null
  is_foreign: boolean | null
  application_deadline: string | null
  expires_at: string | null
  created_at: string
  published_at: string | null
  public_url: string
  description_excerpt: string
  facebook_posted: boolean
  facebook_posted_at: string | null
  facebook_posted_by: string | null
  facebook_post_url: string | null
}

export type JobListingListResponse = {
  items: JobListingItem[]
  next_cursor: string | null
}

/** `facebook` filter accepted by the list and export endpoints. */
export type JobListingFacebookFilter = 'all' | 'not_posted' | 'posted'
